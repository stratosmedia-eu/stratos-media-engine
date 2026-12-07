// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The MP3 probe: every MP3 fixture with a golden is answered byte for byte as the reference ffprobe
//! (`corpus/golden/fixtures-ffprobe/`, two-space indentation) or left to it with a reason; the shapes the probe does not
//! reproduce (pictures, no Xing/Info tag, junk, a tag frame that disagrees with the file) fall back.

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
        "{name}: the gate refuses a served MP3"
    );
    let size = std::fs::metadata(path).expect("size").len();
    Ok(two_spaces(&write_json(
        &result,
        ALL,
        InputFile { filename: name, size },
    )))
}

#[test]
fn mp3_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for (relative, name) in [
        ("mp3/mp3_stereo.mp3", "mp3_stereo.mp3"),
        ("mp3/mp3_mono_22050.mp3", "mp3_mono_22050.mp3"),
        ("mp3/mp3_vbr_lame_stereo.mp3", "mp3_vbr_lame_stereo.mp3"),
        ("mp3/mp3_id3v1.mp3", "mp3_id3v1.mp3"),
        ("mp3/mp3_id3v23_genre_numeric.mp3", "mp3_id3v23_genre_numeric.mp3"),
        ("mp3/mp3_id3v23_genre_rock.mp3", "mp3_id3v23_genre_rock.mp3"),
        ("mp3/mp3_id3v24_genre_numeric.mp3", "mp3_id3v24_genre_numeric.mp3"),
        ("mp3/mp3_id3v24_genre_rock.mp3", "mp3_id3v24_genre_rock.mp3"),
        ("audio_mp3.mp3", "audio_mp3.mp3"),
        ("id3v2_3.mp3", "id3v2_3.mp3"),
        ("id3v2_4.mp3", "id3v2_4.mp3"),
    ] {
        let ours = answer(&fixtures().join(relative), name).expect("served");
        assert_eq!(ours.trim_end(), two_spaces(&golden(name)).trim_end(), "{name}");
    }
}

#[test]
fn a_cover_picture_is_left_to_ffprobe() {
    let path = fixtures().join("mp3/mp3_id3v23_png_cover.mp3");
    assert!(matches!(
        answer(&path, "mp3_id3v23_png_cover.mp3"),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn bytes_that_are_not_the_served_shape_are_left_to_ffprobe() {
    let base = std::fs::read(fixtures().join("mp3/mp3_stereo.mp3")).expect("fixture");
    let probe = |bytes: &[u8]| sme_media::probe(&mut sme_media::source::SliceSource::new(bytes));
    // The Info tag frame cut away: the decoder's analysis would decide duration and bit rate.
    let start = base.windows(4).position(|w| w == b"Info").expect("Info tag");
    let mut no_tag = base.clone();
    no_tag.splice(start - 4 - 32..start + 4, std::iter::empty());
    assert!(matches!(probe(&no_tag), Err(Error::Unsupported(_))));
    // Junk in front of the first frame.
    let mut junk = b"junk".to_vec();
    junk.extend(&base);
    assert!(probe(&junk).is_err());
    // A file longer than the size in the tag says (concatenated, trailing data): `frames` is dropped as in FFmpeg.
    let mut longer = base.clone();
    longer.extend([0u8; 400]);
    assert!(matches!(probe(&longer), Err(Error::Unsupported(_))));
}
