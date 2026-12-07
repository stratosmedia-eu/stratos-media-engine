// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! SoX native with 32-bit PCM: every fixture with a golden is answered byte for byte as the reference ffprobe prints
//! it; data that is not a whole number of blocks and a comment that is not UTF-8 go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/sox")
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
fn sox_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "h278_s32le_8k.sox",
        "h278_s32le_44k_st.sox",
        "h278_s32le_48k_st.sox",
        "h278_s32le_96k_mono.sox",
        "h278_s32le_51.sox",
        "h278_s32be_8k.sox",
        "h278_s32be_st.sox",
        "h278_s32le_comment.sox",
        "h278_s32le_odd.sox",
        "h278_s32le_short.sox",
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
    let base = std::fs::read(fixtures().join("h278_s32le_8k.sox")).expect("fixture");
    let cut = base.get(..base.len() - 2).expect("cut").to_vec();
    let mut extended = base.clone();
    extended.push(0);
    for (what, bytes) in [("cut", cut), ("extended by one byte", extended)] {
        match sme_media::probe_reader(Cursor::new(bytes)) {
            Err(sme_media::Error::Unsupported(text)) => {
                assert!(text.contains("whole number of blocks"), "{what}: {text}")
            }
            other => panic!("{what}: expected a fallback, got {other:?}"),
        }
    }
}
