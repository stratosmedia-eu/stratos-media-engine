// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Sony Wave64 with PCM: every fixture with a golden is answered byte for byte as the reference ffprobe prints it;
//! a cut or extended file and a `summarylist` chunk go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/w64")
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
fn w64_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "s16_8k.w64",
        "s16_44k_st.w64",
        "s16_48k_st.w64",
        "s16_96k_mono.w64",
        "s16_51.w64",
        "s16_quad.w64",
        "s16_3ch.w64",
        "s16_odd.w64",
        "s24.w64",
        "s24_mono.w64",
        "s32.w64",
        "s32_mono.w64",
        "u8.w64",
        "u8_st.w64",
        "short.w64",
        "tagged.w64",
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
    let base = std::fs::read(fixtures().join("s16_8k.w64")).expect("fixture");
    let mut extended = base.clone();
    extended.extend_from_slice(&[0; 64]);
    let cut = base.get(..base.len() - 100).expect("cut").to_vec();
    for (what, bytes) in [("extended", extended), ("cut", cut)] {
        match sme_media::probe_reader(Cursor::new(bytes)) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains("end of the file"), "{what}: {text}"),
            other => panic!("{what}: expected a fallback, got {other:?}"),
        }
    }
}
