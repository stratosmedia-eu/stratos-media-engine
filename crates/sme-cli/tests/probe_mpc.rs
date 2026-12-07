// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Musepack SV7: every MPC fixture with a golden is answered byte for byte as the reference ffprobe prints it;
//! a frame count of zero or above the served limit, and a file with an APE or ID3v1 tag, go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/mpc_probe")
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
fn mpc_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "sv7_44100_100_frames.mpc",
        "sv7_48000_100_frames.mpc",
        "sv7_37800_100_frames.mpc",
        "sv7_32000_100_frames.mpc",
        "sv7_one_frame.mpc",
        "sv7_declared_less.mpc",
        "sv7_version_0x17.mpc",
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
fn an_ape_footer_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("sv7_one_frame.mpc")).expect("fixture");
    bytes.extend_from_slice(b"APETAGEX");
    bytes.extend_from_slice(&[0; 24]);
    assert!(left_to_ffprobe(bytes));
}

#[test]
fn a_zero_frame_count_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("sv7_one_frame.mpc")).expect("fixture");
    bytes[4..8].copy_from_slice(&0u32.to_le_bytes());
    assert!(left_to_ffprobe(bytes));
}

fn left_to_ffprobe(bytes: Vec<u8>) -> bool {
    matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    )
}

/// An SV7 file of 1000 frames at 44.1 kHz whose extradata gives `bands` bands, with 3000 bytes of frame data.
fn sv7(bands: u8) -> Vec<u8> {
    let mut out = b"MP+\x07".to_vec();
    out.extend_from_slice(&1000u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, bands]);
    out.extend_from_slice(&[0; 12]);
    out.resize(24 + 3000, 0x2A);
    out
}

/// Review: the SV7 decoder refuses 32 bands or more and ffprobe fails; SME served the file.
#[test]
fn a_band_count_the_decoder_refuses_is_left_to_ffprobe() {
    for bands in [32, 33, 63] {
        assert!(left_to_ffprobe(sv7(bands)), "{bands}");
    }
    assert!(sme_media::probe_reader(Cursor::new(sv7(31))).is_ok());
}
