// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Raw AC-3 and E-AC-3 (TS-01, through the stream analysis core): every fixture with a golden is answered byte for byte
//! as the reference ffprobe prints it; a file the reference names with a lower score, or with E-AC-3 dependent
//! substreams, goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/ac3")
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
fn raw_ac3_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "ac3_51.ac3",
        "ac3_51_640k.ac3",
        "ac3_mono.ac3",
        "ac3_quad.ac3",
        "ac3_21.ac3",
        "ac3_30.ac3",
        "ac3_st_192k.ac3",
        "eac3_51.eac3",
        "eac3_mono.eac3",
        "eac3_st_192k.eac3",
        "ts01_ac3_mono32k_3s.ac3",
        "ts01_ac3_mono32k_cut.ac3",
        "ts01_eac3_mono32k_3s.eac3",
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
fn raw_ac3_the_reference_scores_lower_or_with_dependent_substreams_is_left_to_ffprobe() {
    // Fewer than seven frames (the reference's score is 1), and a 7.1 E-AC-3 file with dependent frames.
    for name in ["ac3_noise_st_44k.ac3", "eac3_noise_quad.eac3", "eac3_synth_dep_71.eac3"] {
        let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
        assert!(
            matches!(sme_media::probe_reader(file), Err(sme_media::Error::Unsupported(_))),
            "{name} must fall back"
        );
    }
}
