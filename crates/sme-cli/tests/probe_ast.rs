// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Audio Stream: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; the
//! ADPCM tag goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/ast")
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
fn ast_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "h282_mono_22k.ast",
        "h282_mono_44k.ast",
        "h282_mono_8k.ast",
        "h282_odd.ast",
        "h282_quad_22k.ast",
        "h282_s5_1.ast",
        "h282_short.ast",
        "h282_st_22k.ast",
        "h282_st_44k.ast",
        "h282_st_48k.ast",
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
fn the_adpcm_tag_is_left_to_ffprobe() {
    let mut adpcm = std::fs::read(fixtures().join("h282_mono_22k.ast")).expect("fixture");
    if let Some(word) = adpcm.get_mut(8..12) {
        word.copy_from_slice(&[0, 0, 0, 0]);
    }
    match sme_media::probe_reader(Cursor::new(adpcm)) {
        Err(sme_media::Error::Unsupported(_)) => {}
        other => panic!("expected a fallback, got {other:?}"),
    }
}
