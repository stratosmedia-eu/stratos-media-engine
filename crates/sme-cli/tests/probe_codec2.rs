// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! codec2 .c2: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; an audio
//! size that is not a whole number of packets goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/codec2")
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
fn codec2_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "m0_1.c2",
        "m0_10.c2",
        "m0_50.c2",
        "m0_cut_3.c2",
        "m0_tiny.c2",
        "m2_50.c2",
        "m3_cut_2.c2",
        "m4_10.c2",
        "m8_extra.c2",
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
fn a_file_with_no_audio_after_the_header_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("m0_10.c2")).expect("fixture");
    // Seven bytes are the header alone: no container is named from them, so the answer is a fallback.
    assert!(sme_media::probe_reader(Cursor::new(bytes[..7].to_vec())).is_err());
}

#[test]
fn a_bit_rate_of_zero_is_left_out_as_ffprobe_prints_it_as_n_a() {
    let path = fixtures().join("m0_10.c2");
    let mut result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("served");
    result.format.bit_rate = Some(0);
    for stream in &mut result.streams {
        stream.bit_rate = Some(0);
    }
    let size = std::fs::metadata(&path).expect("size").len();
    let json = write_json(
        &result,
        ALL,
        InputFile {
            filename: "m0_10.c2",
            size,
        },
    );
    assert!(!json.contains("\"bit_rate\""), "{json}");
}
