// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! TAK: every TAK fixture with a golden is answered byte for byte as the reference ffprobe prints it; a file
//! with an APE tag, a LAST_FRAME block, or a non-standard channel mask goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/tak")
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
fn tak_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "tak_51_48000_24_layout.tak",
        "tak_frames_info_each.tak",
        "tak_frames_three.tak",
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
fn an_ape_tag_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("tak_51_48000_24_layout.tak")).expect("fixture");
    bytes.extend_from_slice(b"APETAGEX");
    bytes.extend_from_slice(&[0; 24]);
    assert!(left_to_ffprobe(bytes));
}

fn left_to_ffprobe(bytes: Vec<u8>) -> bool {
    matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    )
}

/// Review: the reference takes the sample rate from the first frame's own stream info, so a first frame whose
/// rate differs from STREAMINFO printed 42868 Hz where SME printed 44100.
#[test]
fn a_first_frame_with_another_sample_rate_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("tak_frames_info_each.tak")).expect("fixture");
    assert!(sme_media::probe_reader(Cursor::new(bytes.clone())).is_ok());
    // Byte 37 lies in the sample-rate bits of the stream info that the first frame (at 25) carries.
    bytes[37] = 0;
    assert!(left_to_ffprobe(bytes));
}
