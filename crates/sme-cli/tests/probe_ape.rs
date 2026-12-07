// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Monkey's Audio: every APE fixture with a golden is answered byte for byte as the reference ffprobe prints it;
//! an APE tag at the end, a version the reference refuses, and more than two channels go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/ape_probe")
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
fn ape_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "modern_3990_stereo_44k.ape",
        "modern_3990_8bit.ape",
        "modern_3990_24bit.ape",
        "modern_final_partial.ape",
        "modern_descriptor_extra.ape",
        "modern_seek_skips.ape",
        "legacy_3970_stereo.ape",
        "legacy_3900_mono.ape",
        "legacy_3810.ape",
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
fn an_ape_tag_at_the_end_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("modern_3990_stereo_44k.ape")).expect("fixture");
    bytes.extend_from_slice(b"APETAGEX");
    bytes.extend_from_slice(&[0; 24]);
    assert!(left_to_ffprobe(bytes));
}

#[test]
fn a_version_the_reference_refuses_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("modern_3990_stereo_44k.ape")).expect("fixture");
    bytes[4..6].copy_from_slice(&4100u16.to_le_bytes());
    assert!(left_to_ffprobe(bytes));
}

fn left_to_ffprobe(bytes: Vec<u8>) -> bool {
    matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    )
}

/// A version 3990 stereo 16-bit 44.1 kHz file of three 2000-byte frames whose seek table holds `entries`, at `level`.
fn ape_3990(level: u16, entries: [u32; 3]) -> Vec<u8> {
    let mut out = b"MAC ".to_vec();
    out.extend_from_slice(&3990u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    for word in [52u32, 24, 12, 0, 6000, 0, 0] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(&[0; 16]);
    for half in [level, 0] {
        out.extend_from_slice(&half.to_le_bytes());
    }
    for word in [73728u32, 1000, 3] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for half in [16u16, 2] {
        out.extend_from_slice(&half.to_le_bytes());
    }
    out.extend_from_slice(&44100u32.to_le_bytes());
    for entry in entries {
        out.extend_from_slice(&entry.to_le_bytes());
    }
    out.resize(out.len() + 6000, 0x2A);
    out
}

/// A pre-3930 legacy file at compression `level` (three frames, stereo, 16-bit, 44.1 kHz).
fn ape_3920(level: u16) -> Vec<u8> {
    let mut out = b"MAC ".to_vec();
    for half in [3920u16, level, 0, 2] {
        out.extend_from_slice(&half.to_le_bytes());
    }
    for word in [44100u32, 0, 0, 3, 1000] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for entry in [44u32, 2044, 4044] {
        out.extend_from_slice(&entry.to_le_bytes());
    }
    out.resize(out.len() + 6000, 0x2A);
    out
}

/// Review: the reader refuses a frame above `INT_MAX - 3` bytes (seek entries that far apart), and the decoder
/// refuses compression level 5000 before version 3930; SME served both.
#[test]
fn a_frame_or_level_the_reference_refuses_is_left_to_ffprobe() {
    assert!(sme_media::probe_reader(Cursor::new(ape_3990(2000, [88, 2088, 4088]))).is_ok());
    assert!(left_to_ffprobe(ape_3990(2000, [88, 0xFFFF_FFF0, 0xFFFF_FFFF])));
    assert!(sme_media::probe_reader(Cursor::new(ape_3920(4000))).is_ok());
    assert!(left_to_ffprobe(ape_3920(5000)));
}
