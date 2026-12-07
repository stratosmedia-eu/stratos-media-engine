// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! MPEG-4 Part 2 and MJPEG in MP4/MOV: every fixture of `tests/fixtures/mp4v/` with a golden is answered byte for
//! byte as the reference ffprobe prints it, and the shapes not measured (another codec behind an `mp4v` entry, an MJPEG
//! frame with a limited-range comment) are left to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/mp4v")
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

fn probe(name: &str) -> sme_media::probe::ProbeResult {
    let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
    sme_media::probe_reader(file).expect("probe")
}

#[test]
fn mpeg4_and_mjpeg_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "m4_basic.mp4",
        "m4_bf2.mov",
        "m4_qpel.mp4",
        "m4_aspect43.mp4",
        "m4_aac.mp4",
        "m4_odd.mp4",
        "m4_sar.mov",
        "mj_422.mp4",
        "mj_444.mov",
        "mj_aspect.mp4",
        "mj_odd.mp4",
        "mj_vtag_mjpa.mov",
    ] {
        let result = probe(name);
        let missing = missing_fields(&result, ALL);
        assert!(
            missing.is_empty(),
            "{name}: the gate refuses a served file: {missing:?}"
        );
        let size = std::fs::metadata(fixtures().join(name)).expect("size").len();
        let ours = two_spaces(&write_json(&result, ALL, InputFile { filename: name, size }));
        assert_eq!(ours.trim_end(), two_spaces(&golden(name)).trim_end(), "{name}");
    }
}

#[test]
fn shapes_not_measured_fall_back_with_missing_fields() {
    // An `mp4v` entry whose `esds` says MPEG-2 video is not MPEG-4 Part 2.
    let mpeg2 = missing_fields(&probe("mpeg2_mp4.mp4"), ALL);
    assert!(mpeg2.contains(&"streams.video_signal"), "{mpeg2:?}");
    // The `CS=ITU601` comment makes the decoder name a limited-range format the reader does not model.
    let limited = missing_fields(&probe("mj_yuv420p_unofficial.mp4"), ALL);
    assert!(limited.contains(&"streams.pix_fmt"), "{limited:?}");
}
