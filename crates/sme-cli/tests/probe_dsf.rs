// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! DSD Stream File: every DSF fixture with a golden is answered byte for byte as the reference
//! ffprobe prints it; a file with no data or unhandled ID3 tags goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/dsf")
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
fn dsf_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "lsbf_mono.dsf",
        "msbf_stereo_id3.dsf",
        "surround_3ch.dsf",
        "quad_4ch.dsf",
        "surround_4ch.dsf",
        "surround_5ch.dsf",
        "surround_6ch.dsf",
        "half_us_16k.dsf",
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
    let bytes = std::fs::read(fixtures().join("no_data.dsf")).expect("fixture");
    match sme_media::probe_reader(Cursor::new(bytes)) {
        Err(sme_media::Error::Unsupported(text)) => assert!(text.contains("DSF without audio data"), "{text}"),
        other => panic!("expected a fallback, got {other:?}"),
    }
}

#[test]
fn id3_metadata_with_tags_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("id3_with_tag.dsf")).expect("fixture");
    match sme_media::probe_reader(Cursor::new(bytes)) {
        Err(sme_media::Error::Unsupported(text)) => assert!(text.contains("ID3"), "{text}"),
        other => panic!("expected a fallback, got {other:?}"),
    }
}

#[test]
fn a_cut_header_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("cut_header.dsf")).expect("fixture");
    match sme_media::probe_reader(Cursor::new(bytes)) {
        Err(sme_media::Error::Unsupported(_)) => {}
        other => panic!("expected a fallback, got {other:?}"),
    }
}

/// A stereo DSF header (1-bit LSB first, 2.8224 MHz, 4096-byte blocks) with `samples` per channel, `data` bytes after
/// the 92-byte header, the data chunk size field `data_field` and the metadata offset `id3`, followed by `tail`.
fn dsf(samples: u64, data: usize, data_field: u64, id3: u64, tail: &[u8]) -> Vec<u8> {
    let total = (92 + data + tail.len()) as u64;
    let mut out = b"DSD ".to_vec();
    for word in [28u64, total, id3] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&52u64.to_le_bytes());
    for word in [1u32, 0, 2, 2, 2_822_400, 1] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.extend_from_slice(&samples.to_le_bytes());
    out.extend_from_slice(&4096u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_field.to_le_bytes());
    out.resize(92 + data, 0x55);
    out.extend_from_slice(tail);
    out
}

fn left_to_ffprobe(bytes: Vec<u8>) -> bool {
    matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    )
}

/// Review: with a data chunk size of 12 the reader's first packet is already past `data_end`, so ffprobe
/// prints no start time; SME printed 0.
#[test]
fn an_empty_data_chunk_is_left_to_ffprobe() {
    assert!(left_to_ffprobe(dsf(1 << 20, 4908, 12, 0, &[])));
    assert!(sme_media::probe_reader(Cursor::new(dsf(1 << 20, 4908, 13, 0, &[]))).is_ok());
}

/// Review: a first packet that is also the last one, with more data than samples, takes the reader's trimming
/// path, which fails for a sample count of 0 (no start time in ffprobe).
#[test]
fn a_first_packet_that_is_also_the_last_is_left_to_ffprobe() {
    assert!(left_to_ffprobe(dsf(0, 8192, 12 + 8192, 0, &[])));
}

/// Review: `ff_id3v2_read` reads on past an empty tag, so a tag after it reaches ffprobe's format tags.
#[test]
fn an_empty_id3_tag_followed_by_another_is_left_to_ffprobe() {
    let frame = [b"TIT2".as_slice(), &6u32.to_be_bytes(), &[0, 0, 0], b"hello"].concat();
    let tag = [b"ID3\x03\x00\x00\x00\x00\x00".as_slice(), &[frame.len() as u8], &frame].concat();
    let empty = b"ID3\x03\x00\x00\x00\x00\x00\x00";
    let tail = [empty.as_slice(), &tag].concat();
    assert!(left_to_ffprobe(dsf(1 << 20, 4096, 12 + 4096, 92 + 4096, &tail)));
    assert!(sme_media::probe_reader(Cursor::new(dsf(1 << 20, 4096, 12 + 4096, 92 + 4096, empty))).is_ok());
}
