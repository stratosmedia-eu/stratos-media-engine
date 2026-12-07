// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Ensoniq Paris Audio File: every PCM fixture with a golden is answered byte for byte as the reference
//! ffprobe prints it; a file with no data or 24-bit PCM goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/epaf")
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
fn epaf_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "epaf_le_s16_mono_8000.epaf",
        "epaf_le_s8_stereo_22050.epaf",
        "epaf_be_s16_stereo_11025.epaf",
        "epaf_be_s8_mono_44100.epaf",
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
fn a_header_without_data_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("no_data.epaf")).expect("fixture");
    match sme_media::probe_reader(Cursor::new(bytes)) {
        Err(sme_media::Error::Unsupported(text)) => assert!(text.contains("no EPAF data"), "{text}"),
        other => panic!("expected a fallback, got {other:?}"),
    }
}

#[test]
fn codec_1_24bit_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("codec_1_24bit.epaf")).expect("fixture");
    match sme_media::probe_reader(Cursor::new(bytes)) {
        Err(sme_media::Error::Unsupported(text)) => assert!(text.contains("24-bit"), "{text}"),
        other => panic!("expected a fallback, got {other:?}"),
    }
}

/// Review: a big-endian mono 16-bit file at 48 kHz with 1001 data bytes is 501 ticks; ffprobe prints
/// the stream's 501/48000 s as 0.010437 but the format's, held in microseconds and rounded, as 0.010438.
#[test]
fn the_format_duration_is_rounded_to_microseconds_as_ffprobe_holds_it() {
    let mut bytes = b" paf".to_vec();
    bytes.extend_from_slice(&[0; 8]);
    for value in [48_000u32, 0, 1] {
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    bytes.resize(2048, 0);
    bytes.extend((0..1001u32).map(|i| (i % 251) as u8));
    let size = bytes.len() as u64;
    let result = sme_media::probe_reader(Cursor::new(bytes)).expect("served");
    let json = write_json(
        &result,
        ALL,
        InputFile {
            filename: "odd.fap",
            size,
        },
    );
    assert!(json.contains("\"duration\": \"0.010437\""), "stream: {json}");
    assert!(json.contains("\"duration\": \"0.010438\""), "format: {json}");
}
