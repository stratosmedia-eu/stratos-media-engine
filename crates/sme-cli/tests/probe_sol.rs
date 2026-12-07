// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Sierra SOL: every PCM fixture with a golden is answered byte for byte as the reference ffprobe prints it; a DPCM
//! file goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/sol")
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
fn sol_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "m0b8d_t00.sol",
        "m0b8d_t04.sol",
        "m0b8d_t10.sol",
        "m0b8d_t14.sol",
        "m0c0d_t00.sol",
        "m0c0d_t04.sol",
        "m0c0d_t10.sol",
        "m0c0d_t14.sol",
        "m0c8d_t00.sol",
        "m0c8d_t04.sol",
        "m0c8d_t10.sol",
        "m0c8d_t14.sol",
        "m0c8d_t14_rate44k.sol",
        "m0c0d_t10_ext.sol",
        "m0b8d_t00_cut.sol",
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
fn a_dpcm_file_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("m0c0d_t00.sol")).expect("fixture");
    let mut dpcm = bytes.clone();
    dpcm[8] = 0x01;
    match sme_media::probe_reader(Cursor::new(dpcm)) {
        Err(sme_media::Error::Unsupported(text)) => {
            assert!(text.contains("DPCM"), "{text}");
        }
        other => panic!("expected a fallback, got {other:?}"),
    }
}
