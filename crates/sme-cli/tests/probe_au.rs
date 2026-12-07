// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Sun AU with PCM: every fixture with a golden is answered byte for byte as the reference ffprobe prints it;
//! a data size that is unknown or does not end at the end of the file, a negative data size and an ADPCM encoding go to
//! ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/au")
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
fn au_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "alaw.au",
        "f32.au",
        "f64.au",
        "mulaw.au",
        "s16_48k_st.au",
        "s16_51.au",
        "s16_8k.au",
        "s16_96k_mono.au",
        "s16_quad.au",
        "s24.au",
        "s32.au",
        "s8.au",
        "short.au",
        "tagged.au",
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
    let base = std::fs::read(fixtures().join("s16_48k_st.au")).expect("fixture");
    let mut extended = base.clone();
    extended.extend_from_slice(&[0; 64]);
    let mut unknown = base.clone();
    unknown.get_mut(8..12).expect("data size").copy_from_slice(&[0xff; 4]);
    let mut negative = base.clone();
    negative
        .get_mut(8..12)
        .expect("data size")
        .copy_from_slice(&[0x80, 0, 0, 0]);
    let cut = base.get(..base.len() - 100).expect("cut").to_vec();
    for (what, bytes, reason) in [
        ("extended", extended, "does not end at the end"),
        ("cut", cut, "does not end at the end"),
        ("unknown size", unknown, "unknown"),
        ("negative size", negative, "AU header"),
    ] {
        match sme_media::probe_reader(Cursor::new(bytes)) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains(reason), "{what}: {text}"),
            other => panic!("{what}: expected a fallback, got {other:?}"),
        }
    }
}
