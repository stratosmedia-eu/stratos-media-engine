// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Yamaha SMAF: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; a file
//! with no data after the header goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/mmf")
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
fn mmf_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "r4k.mmf",
        "r8k.mmf",
        "r11k.mmf",
        "r22k.mmf",
        "r44k.mmf",
        "r22k_short.mmf",
        "st22k.mmf",
        "st44k.mmf",
        "r22k_cut_1.mmf",
        "r22k_cut_3.mmf",
        "r22k_extended_1.mmf",
        "r22k_one_byte.mmf",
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
fn a_file_with_no_data_after_the_header_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("r22k.mmf")).expect("fixture");
    let header_end = bytes.windows(3).position(|w| w == b"Awa").expect("Awa chunk") + 8;
    match sme_media::probe_reader(Cursor::new(bytes[..header_end].to_vec())) {
        Err(sme_media::Error::Unsupported(text)) => {
            assert!(text.contains("no SMAF data"), "{text}");
        }
        other => panic!("expected a fallback, got {other:?}"),
    }
}
