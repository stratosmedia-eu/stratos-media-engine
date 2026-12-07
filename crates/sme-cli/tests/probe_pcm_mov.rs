// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! PCM in QuickTime files: every PCM MOV fixture with a golden is answered byte for byte as the reference ffprobe
//! (`corpus/golden/fixtures-ffprobe/`, two-space indentation) or left to it with a reason; the sample
//! entries not measured (lpcm version 2, a-law, mu-law, 64-bit float, 8-bit signed) fall back.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use sme_media::Error;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures")
}

fn golden(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-ffprobe")
        .join(format!("{name}.json"));
    std::fs::read_to_string(path).expect("golden")
}

/// Some goldens keep ffprobe's four-space indentation, others were re-indented to two spaces (J04); both sides are
/// compared in two-space form with ffprobe's empty list as `[]`.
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

fn answer(path: &Path, name: &str) -> Result<String, Error> {
    let file = std::fs::File::open(path).expect("fixture");
    let result = sme_media::probe_reader(file)?;
    assert!(
        missing_fields(&result, ALL).is_empty(),
        "{name}: the gate refuses a served PCM MOV"
    );
    let size = std::fs::metadata(path).expect("size").len();
    Ok(two_spaces(&write_json(
        &result,
        ALL,
        InputFile { filename: name, size },
    )))
}

#[test]
fn pcm_mov_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "pcm_f32le_stereo_44k.mov",
        "pcm_s24le_stereo_48k.mov",
        "pcm_s32le_mono_44k.mov",
        "pcm_u8_mono_8k.mov",
    ] {
        let ours = answer(&fixtures().join("mov").join(name), name).expect("served");
        assert_eq!(ours.trim_end(), two_spaces(&golden(name)).trim_end(), "{name}");
    }
}
