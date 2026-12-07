// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! AIFF and AIFC with PCM: every fixture with a golden is answered byte for byte as the reference ffprobe prints it;
//! compressed AIFC codecs, an `ID3 ` chunk, a cut sound chunk, an empty text chunk and a layout that names none go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/aiff")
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
fn pcm_aiff_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "aiff_71_chan_unnamed.aiff",
        "aifc_alaw.aifc",
        "aifc_f32be.aifc",
        "aifc_f64be.aifc",
        "aifc_in24.aifc",
        "aifc_in32.aifc",
        "aifc_none.aifc",
        "aifc_s16le.aifc",
        "aifc_s16le_st_48k.aifc",
        "aifc_twos.aifc",
        "aifc_ulaw.aifc",
        "aiff_51_chan.aiff",
        "aiff_chan_bitmap_before.aiff",
        "aiff_chan_stereo_tag.aiff",
        "aiff_quad_chan.aiff",
        "aiff_s16be.aiff",
        "aiff_s16be_st_48k.aiff",
        "aiff_s24be.aiff",
        "aiff_s24be_mono_48k.aiff",
        "aiff_s32be.aiff",
        "aiff_s8.aiff",
        "aiff_ssnd_offset4.aiff",
        "aiff_tags.aiff",
        "aiff_tags_after.aiff",
        "aiff_tags_twice.aiff",
        "aiff_tags_utf8.aiff",
        "aiff_u8_raw.aiff",
        "aiff_unknown_chunk.aiff",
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
        ("aifc_ima4.aifc", "COMM chunk"),
        ("aiff_id3.aiff", "ID3"),
        ("aiff_cut_half.aiff", "past the end"),
        ("aiff_tags_empty.aiff", "text chunk"),
    ] {
        let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
        match sme_media::probe_reader(file) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains(reason), "{name}: {text}"),
            other => panic!("{name}: expected a fallback, got {other:?}"),
        }
    }
}
