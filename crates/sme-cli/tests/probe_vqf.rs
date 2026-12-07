// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! TwinVQ: every VQF fixture with a golden is answered byte for byte as the reference ffprobe prints it; a header
//! the reference refuses, more than two channels, and a file with no frames go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/vqf_probe")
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
fn vqf_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "mono_22050_32k.vqf",
        "stereo_22050_40k.vqf",
        "stereo_44100_96k.vqf",
        "mono_11025_8k.vqf",
        "data_cut_partial_frame.vqf",
        "tags_title_author.vqf",
        "tags_copyright_comment.vqf",
        "dsiz_chunk.vqf",
        "known_version_00052200.vqf",
        "unknown_version.vqf",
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
fn three_channels_are_left_to_ffprobe() {
    // The reference's decoder refuses more than two channels, so ffprobe prints nothing: 3 channels, 96 kbit/s, 22 kHz.
    let mut bytes = b"TWIN97012000".to_vec();
    bytes.extend_from_slice(&20u32.to_be_bytes());
    bytes.extend_from_slice(b"COMM");
    bytes.extend_from_slice(&12u32.to_be_bytes());
    for word in [2u32, 96, 22] {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
    bytes.extend_from_slice(b"DATA");
    bytes.extend_from_slice(&100u32.to_be_bytes());
    bytes.extend(std::iter::repeat_n(0x55u8, 100));
    assert!(left_to_ffprobe(bytes));
}

#[test]
fn a_header_without_frames_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("mono_22050_32k.vqf")).expect("fixture");
    assert!(left_to_ffprobe(bytes[..40].to_vec()));
}

fn left_to_ffprobe(bytes: Vec<u8>) -> bool {
    matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    )
}
