// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Musepack SV8: every SV8 fixture with a golden is answered byte for byte as the reference ffprobe prints it;
//! an APE footer, no whole frame, and more than two channels go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/mpc8_probe")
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
fn mpc8_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "sv8_44100_stereo.mpc",
        "sv8_44100_mono.mpc",
        "sv8_44100_shift1.mpc",
        "sv8_44100_shift3.mpc",
        "sv8_37800_stereo.mpc",
        "sv8_silence.mpc",
        "sv8_no_packets.mpc",
        "sv8_truncated_packet.mpc",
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
    let mut bytes = std::fs::read(fixtures().join("sv8_44100_mono.mpc")).expect("fixture");
    bytes.extend_from_slice(b"APETAGEX");
    bytes.extend_from_slice(&[0; 24]);
    assert!(left_to_ffprobe(bytes));
}

#[test]
fn a_file_with_no_whole_frame_is_left_to_ffprobe() {
    // A stream header with zero samples (the reference's duration is 0, which this probe does not serve), then `SE`.
    let mut bytes = b"MPCK".to_vec();
    bytes.extend_from_slice(b"SH");
    bytes.push(12);
    // CRC, version 8, samples 0, silence 0, extradata 0 and 0.
    bytes.extend_from_slice(&[0x78, 0x56, 0x34, 0x12, 8, 0, 0, 0, 0]);
    bytes.extend_from_slice(b"SE\x03");
    assert!(left_to_ffprobe(bytes));
}

fn left_to_ffprobe(bytes: Vec<u8>) -> bool {
    matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    )
}

/// An SV8 file: `MPCK`, a `pad`-byte `XX` chunk, an `SH` packet (44.1 kHz stereo, 115207 samples, `bands` bands),
/// then 3000 bytes in an `AP` packet.
fn sv8(pad: usize, bands: u8) -> Vec<u8> {
    fn chunk(tag: &[u8; 2], payload: &[u8]) -> Vec<u8> {
        // The size counts the tag, the size bytes and the payload.
        let size: Vec<u8> = if 3 + payload.len() < 0x80 {
            vec![(3 + payload.len()) as u8]
        } else {
            let total = 4 + payload.len();
            vec![0x80 | (total >> 7) as u8, (total & 0x7F) as u8]
        };
        [tag.as_slice(), &size, payload].concat()
    }
    let samples = [0x87, 0x84, 0x07];
    let sh = [&[0x78, 0x56, 0x34, 0x12, 8][..], &samples, &[0, bands - 1, 0x19]].concat();
    let mut out = b"MPCK".to_vec();
    if pad > 0 {
        out.extend_from_slice(&chunk(b"XX", &vec![0; pad]));
    }
    out.extend_from_slice(&chunk(b"SH", &sh));
    out.extend_from_slice(&chunk(b"AP", &[0x2A; 3000]));
    out
}

/// Review: the reference stops at its first 2048-byte probe with score 49 when the `SH` packet ends past it,
/// and the SV8 decoder refuses 32 bands; SME printed score 100 and served the 32-band file.
#[test]
fn a_late_stream_header_and_32_bands_are_left_to_ffprobe() {
    assert!(sme_media::probe_reader(Cursor::new(sv8(20, 27))).is_ok());
    assert!(left_to_ffprobe(sv8(3000, 27)));
    assert!(left_to_ffprobe(sv8(20, 32)));
}
