// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Ubisoft APM: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; a data size
//! that is not the rest of the file goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/apm")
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
fn apm_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "h284_long_mono.apm",
        "h284_mono_22k.apm",
        "h284_mono_44k.apm",
        "h284_mono_8k.apm",
        "h284_mono_odd.apm",
        "h284_short.apm",
        "h284_st_22k.apm",
        "h284_st_44k.apm",
        "h284_st_48k.apm",
        "h284_st_8k.apm",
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
fn a_data_size_that_is_not_the_rest_of_the_file_is_left_to_ffprobe() {
    let mut extended = std::fs::read(fixtures().join("h284_mono_22k.apm")).expect("fixture");
    extended.push(0);
    match sme_media::probe_reader(Cursor::new(extended)) {
        Err(sme_media::Error::Unsupported(text)) => assert!(text.contains("not the rest of the file"), "{text}"),
        other => panic!("expected a fallback, got {other:?}"),
    }
}
