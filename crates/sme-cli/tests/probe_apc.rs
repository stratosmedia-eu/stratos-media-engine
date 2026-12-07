// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! CRYO APC: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; a file
//! with no audio after the header goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/apc")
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
fn apc_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "mono_4000.apc",
        "mono_8000.apc",
        "mono_11025.apc",
        "mono_22050.apc",
        "mono_44100.apc",
        "mono_odd.apc",
        "mono_short.apc",
        "mono_large.apc",
        "stereo_22050.apc",
        "stereo_8000.apc",
        "flag2.apc",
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
    let bytes = std::fs::read(fixtures().join("mono_22050.apc")).expect("fixture");
    match sme_media::probe_reader(Cursor::new(bytes[..32].to_vec())) {
        Err(sme_media::Error::Unsupported(text)) => {
            assert!(text.contains("no APC audio"), "{text}");
        }
        other => panic!("expected a fallback, got {other:?}"),
    }
}
