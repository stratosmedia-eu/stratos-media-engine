// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Sony PS3 MSF: every served fixture with a golden is answered byte for byte as the reference
//! ffprobe prints it; invalid or unsupported files go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/msf")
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
fn msf_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "mp3_stereo_44k.msf",
        "pcm_s16be_mono_22k.msf",
        "pcm_s16le_stereo_44k.msf",
        "adpcm_psx_stereo_32k.msf",
        "atrac3_stereo_44k_c4.msf",
        "atrac3_stereo_44k_c5.msf",
        "atrac3_stereo_44k_c6.msf",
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
fn joint_stereo_with_one_channel_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("joint_mono.msf")).expect("fixture");
    match sme_media::probe_reader(Cursor::new(bytes)) {
        Err(sme_media::Error::Unsupported(text)) => {
            assert!(text.contains("joint stereo"), "{text}");
        }
        other => panic!("expected a fallback, got {other:?}"),
    }
}

#[test]
fn bad_channels_is_rejected() {
    let bytes = std::fs::read(fixtures().join("bad_channels.msf")).expect("fixture");
    assert!(sme_media::probe_reader(Cursor::new(bytes)).is_err());
}

#[test]
fn short_header_is_rejected() {
    let bytes = std::fs::read(fixtures().join("no_data.msf")).expect("fixture");
    assert!(sme_media::probe_reader(Cursor::new(bytes)).is_err());
}

/// Review: the reader holds the size in a C `int`, so a size above `i32::MAX` gives the reference a
/// duration of 0; such files go to ffprobe instead of getting a duration from the unsigned size.
#[test]
fn a_size_above_the_readers_int_is_left_to_ffprobe() {
    for (codec, size) in [(0u32, 0xFFFF_FFF0u32), (3, 0xFFFF_FFFF), (1, 0x8000_0000)] {
        let mut bytes = b"MSFC".to_vec();
        for value in [codec, 2, size, 44_100] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.resize(0x40, 0);
        bytes.extend((0..4000u32).map(|i| (i % 251) as u8));
        match sme_media::probe_reader(Cursor::new(bytes)) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains("int"), "{text}"),
            other => panic!("codec {codec}, size {size:#x}: expected a fallback, got {other:?}"),
        }
    }
}
