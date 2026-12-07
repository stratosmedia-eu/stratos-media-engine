// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! 4 to 8 channel PCM in QuickTime files with a `chan` box: every fixture with a golden whose layout is a named native
//! one is answered byte for byte as the reference ffprobe prints it, custom layouts (`N channels (FC+FL+FR)`) included.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/chan")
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
    sme_media::probe_reader(std::fs::File::open(fixtures().join(name)).expect("fixture")).expect("probe")
}

#[test]
fn named_channel_layouts_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "chan_40_s16le.mov",
        "chan_50_s16le.mov",
        "chan_51side_s16le.mov",
        "chan_51side_s24le.mov",
        "chan_60front_s16le.mov",
        "chan_61_s16le.mov",
        "chan_71_s16le.mov",
        "chan_71_f32le.mov",
        "chan_71wide_s16le.mov",
        "chan_71widebs_s16le.mov",
        "chan_hex_s16le.mov",
        "chan_oct_s16le.mov",
        "chan_quad_s16le.mov",
        "chan_tag_mpeg30b.mov",
        "chan_tag_mpeg51c.mov",
        "chan_tag_smpte_dtv.mov",
        "chan_tag_ambisonic_b.mov",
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
fn a_tag_with_channels_this_reader_has_no_name_for_is_left_to_ffprobe() {
    let file = std::fs::File::open(fixtures().join("chan_tag_tmh_std.mov")).expect("fixture");
    match sme_media::probe_reader(file) {
        Err(_) => {}
        Ok(result) => assert!(
            !missing_fields(&result, ALL).is_empty(),
            "served although two channels have no name here"
        ),
    }
}
