// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Microsoft xWMA: every xWMA fixture with a golden is answered byte for byte as the reference ffprobe prints it;
//! a header the reference refuses, or a codec extradata, goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/xwma")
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
fn xwma_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "wmav2_stereo_44k.xwma",
        "wmav2_mono_22k_48kbps.xwma",
        "wmapro_6ch_dpds.xwma",
        "data_size_zero.xwma",
        "data_size_0x80000000.xwma",
        "data_size_smaller.xwma",
        "partial_last_block.xwma",
        "dpds_trailing_junk.xwma",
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
    let bytes = std::fs::read(fixtures().join("wmav2_stereo_44k.xwma")).expect("fixture");
    assert!(left_to_ffprobe(bytes[..30].to_vec()));
}

#[test]
fn a_wma_stream_with_codec_extradata_is_left_to_ffprobe() {
    // The reference fails to open the WMA Professional decoder when the file carries 18 bytes of extradata.
    assert!(left_to_ffprobe(extradata_file()));
}

/// The reference refuses an extradata-carrying WMA Professional fmt chunk (generated `gen.py` variant 09).
fn extradata_file() -> Vec<u8> {
    let extra: Vec<u8> = (0..18).collect();
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&0x162u16.to_le_bytes());
    fmt.extend_from_slice(&6u16.to_le_bytes());
    fmt.extend_from_slice(&48000u32.to_le_bytes());
    fmt.extend_from_slice(&24000u32.to_le_bytes());
    fmt.extend_from_slice(&2230u16.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    fmt.extend_from_slice(&(extra.len() as u16).to_le_bytes());
    fmt.extend_from_slice(&extra);
    let mut body = b"XWMAfmt ".to_vec();
    body.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    body.extend_from_slice(&fmt);
    body.extend_from_slice(b"data");
    body.extend_from_slice(&30000u32.to_le_bytes());
    body.extend(std::iter::repeat_n(0u8, 30000));
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn left_to_ffprobe(bytes: Vec<u8>) -> bool {
    matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    )
}

/// A WMA v2 stereo 44.1 kHz file with the byte rate `byte_rate` and no extradata.
fn wmav2_file(byte_rate: u32) -> Vec<u8> {
    let mut fmt = Vec::new();
    for half in [0x161u16, 2] {
        fmt.extend_from_slice(&half.to_le_bytes());
    }
    for word in [44100u32, byte_rate] {
        fmt.extend_from_slice(&word.to_le_bytes());
    }
    for half in [2230u16, 16, 0] {
        fmt.extend_from_slice(&half.to_le_bytes());
    }
    let mut body = b"XWMAfmt ".to_vec();
    body.extend_from_slice(&18u32.to_le_bytes());
    body.extend_from_slice(&fmt);
    body.extend_from_slice(b"data");
    body.extend_from_slice(&22300u32.to_le_bytes());
    body.extend(std::iter::repeat_n(0u8, 22300));
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&38u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// Review: the reference keeps the bit rate in a C `int` (a byte rate of 0x10000000 makes it negative) and the
/// WMA v2 decoder refuses large bits per sample (`byte_offset_bits` above `MIN_CACHE_BITS`, 0x0FFFFFFF); SME served both.
#[test]
fn a_wmav2_bit_rate_the_decoder_refuses_is_left_to_ffprobe() {
    assert!(left_to_ffprobe(wmav2_file(0x1000_0000)));
    assert!(left_to_ffprobe(wmav2_file(0x0FFF_FFFF)));
    assert!(sme_media::probe_reader(Cursor::new(wmav2_file(6000))).is_ok());
}
