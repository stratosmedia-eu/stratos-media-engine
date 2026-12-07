// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The FLAC probe: every FLAC fixture with a golden is answered byte for byte as the reference ffprobe
//! (`corpus/golden/fixtures-ffprobe/`, two-space indentation) or left to it with a reason; the shapes the probe does not
//! reproduce (pictures, cue sheets, comments FFmpeg acts on, files of fewer than two frames) fall back.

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
        "{name}: the gate refuses a served FLAC"
    );
    let size = std::fs::metadata(path).expect("size").len();
    Ok(two_spaces(&write_json(
        &result,
        ALL,
        InputFile { filename: name, size },
    )))
}

#[test]
fn flac_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for (relative, name) in [
        ("audio_flac.flac", "audio_flac.flac"),
        ("flac/flac_stereo_48k_16.flac", "flac_stereo_48k_16.flac"),
        ("flac/flac_stereo_48k_24.flac", "flac_stereo_48k_24.flac"),
    ] {
        let ours = answer(&fixtures().join(relative), name).expect("served");
        assert_eq!(ours.trim_end(), two_spaces(&golden(name)).trim_end(), "{name}");
    }
}

#[test]
fn a_cover_picture_is_left_to_ffprobe() {
    for name in ["flac/flac_png_cover.flac", "flac/flac_tags_cover.flac"] {
        assert!(
            matches!(answer(&fixtures().join(name), name), Err(Error::Unsupported(_))),
            "{name}"
        );
    }
}

#[test]
fn bytes_that_are_not_the_served_shape_are_left_to_ffprobe() {
    let base = std::fs::read(fixtures().join("flac/flac_stereo_48k_16.flac")).expect("fixture");
    let probe = |bytes: &[u8]| sme_media::probe(&mut sme_media::source::SliceSource::new(bytes));
    assert!(probe(&base).is_ok());
    // Cut inside the second frame: ffprobe prints no start time then.
    let cut = base.get(..base.len().clamp(8300, 9000)).expect("long enough");
    assert!(matches!(probe(cut), Err(Error::Unsupported(_) | Error::Malformed(_))));
    // An ID3v2 tag in front is not read here.
    let mut tagged = b"ID3\x04\0\0\0\0\0\0".to_vec();
    tagged.extend(&base);
    assert!(probe(&tagged).is_err());
    // A sample count of zero (a stream of unknown length).
    let mut open_ended = base.clone();
    let at = 4 + 4 + 13;
    if let Some(slot) = open_ended.get_mut(at..at + 5) {
        slot.copy_from_slice(&[slot[0] & 0xf0, 0, 0, 0, 0]);
    }
    assert!(matches!(probe(&open_ended), Err(Error::Unsupported(_))));
}
