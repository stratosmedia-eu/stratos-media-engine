// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Konami PS2 SVAG: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; a file
//! with more than two channels or a data size under one block goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/svag")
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
fn svag_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "align32_mono.svag",
        "mono_22050.svag",
        "mono_44100.svag",
        "mono_8000.svag",
        "mono_cut.svag",
        "mono_extended.svag",
        "mono_odd_size.svag",
        "stereo_22050.svag",
        "stereo_48000.svag",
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
fn a_data_size_under_one_block_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("mono_22050.svag")).expect("fixture");
    bytes[4..8].copy_from_slice(&15u32.to_le_bytes());
    match sme_media::probe_reader(Cursor::new(bytes)) {
        Err(sme_media::Error::Unsupported(text)) => {
            assert!(text.contains("under one block"), "{text}");
        }
        other => panic!("expected a fallback, got {other:?}"),
    }
}
