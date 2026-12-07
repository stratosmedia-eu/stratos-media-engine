// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! QCP: every QCP fixture with a golden is answered byte for byte as the reference ffprobe prints it; a header
//! the reference refuses, or a zero sample rate, goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/qcp")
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
fn qcp_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "qcelp_fixed_8k.qcp",
        "evrc_fixed_8k.qcp",
        "smv_fixed_8k.qcp",
        "4gv_fixed_8k.qcp",
        "qcelp_variable_rate.qcp",
        "no_data_chunk.qcp",
        "vrat_flag_one.qcp",
        "partial_last_packet.qcp",
        "rate_size_0xff.qcp",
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
fn a_cut_header_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("qcelp_fixed_8k.qcp")).expect("fixture");
    assert!(left_to_ffprobe(bytes[..100].to_vec()));
}

#[test]
fn a_zero_bit_rate_has_no_duration_and_no_bit_rate() {
    // The reference prints no duration and no bit rate for a zero bit rate (variants 14, 29, 32).
    let mut bytes = std::fs::read(fixtures().join("qcelp_fixed_8k.qcp")).expect("fixture");
    bytes[120..122].copy_from_slice(&[0, 0]);
    let result = sme_media::probe_reader(Cursor::new(bytes)).expect("served");
    assert!(missing_fields(&result, ALL).is_empty());
    assert_eq!(result.format.duration, None);
    assert_eq!(result.streams[0].bit_rate, None);
}

#[test]
fn a_zero_sample_rate_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("qcelp_fixed_8k.qcp")).expect("fixture");
    bytes[126..128].copy_from_slice(&[0, 0]);
    assert!(left_to_ffprobe(bytes));
}

fn left_to_ffprobe(bytes: Vec<u8>) -> bool {
    matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    )
}
