// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! TTA with APEv2 tags: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; encrypted
//! streams, a wrong header CRC, a depth the decoder refuses, a cut last frame, an ID3v1 tag and a cover in the APE tag go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/tta")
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
fn tta_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "mono_44100.tta",
        "stereo_48000.tta",
        "tta_51_16_44k.tta",
        "tta_51_16_48k.tta",
        "tta_51_16_96k.tta",
        "tta_51_24_44k.tta",
        "tta_51_24_48k.tta",
        "tta_51_24_96k.tta",
        "tta_51_8_44k.tta",
        "tta_51_8_48k.tta",
        "tta_51_8_96k.tta",
        "tta_mono_16_44k.tta",
        "tta_mono_16_48k.tta",
        "tta_mono_16_96k.tta",
        "tta_mono_24_44k.tta",
        "tta_mono_24_48k.tta",
        "tta_mono_24_96k.tta",
        "tta_mono_8_44k.tta",
        "tta_mono_8_48k.tta",
        "tta_mono_8_96k.tta",
        "tta_notags_51_16_48k.tta",
        "tta_notags_mono_16_48k.tta",
        "tta_notags_st_16_48k.tta",
        "tta_st_16_44k.tta",
        "tta_st_16_48k.tta",
        "tta_st_16_96k.tta",
        "tta_st_24_44k.tta",
        "tta_st_24_48k.tta",
        "tta_st_24_96k.tta",
        "tta_st_8_44k.tta",
        "tta_st_8_48k.tta",
        "tta_st_8_96k.tta",
        "tta_s20_21_44k.tta",
        "tta_s20_50_44k.tta",
        "tta_s20_71_44k.tta",
        "tta_s20_ape_dups.tta",
        "tta_s20_ape_header.tta",
        "tta_s20_ape_tags.tta",
        "tta_s20_bitexact.tta",
        "tta_s20_bps_12.tta",
        "tta_s20_channels_7.tta",
        "tta_s20_channels_9.tta",
        "tta_s20_one_frame_44k.tta",
        "tta_s20_quad_44k.tta",
        "tta_s20_rate_12345.tta",
        "tta_s20_rate_8000.tta",
        "tta_s20_s16_mono_8k.tta",
        "tta_s20_s24_mono_8k.tta",
        "tta_s20_short_44k.tta",
        "tta_s20_total_short.tta",
        "tta_s20_trailing_junk.tta",
        "tta_s20_u8_mono_8k.tta",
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
        ("tta_s20_ape_cover.tta", "binary item"),
        ("tta_s20_bps_32.tta", "depth"),
        ("tta_s20_crc_header.tta", "wrong CRC"),
        ("tta_s20_cut_last_frame.tta", "past the end"),
        ("tta_s20_id3v1_only.tta", "ID3v1"),
        ("tta_s20_version2.tta", "encrypted"),
    ] {
        let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
        match sme_media::probe_reader(file) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains(reason), "{name}: {text}"),
            other => panic!("{name}: expected a fallback, got {other:?}"),
        }
    }
}
