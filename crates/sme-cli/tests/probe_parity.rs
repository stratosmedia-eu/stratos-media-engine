// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Full ffprobe parity: whenever the gate lets `sme` answer a probe, the answer is the reference ffprobe's output
//! byte for byte (`corpus/golden/fixtures-ffprobe/`, run with `-show_streams -show_format -show_chapters`), and the progressive
//! H.264/AAC MP4 and MOV fixtures are answered. A file the gate refuses is not compared (it goes to ffprobe).

#[path = "../../sme-media/tests/common/json.rs"]
mod json;
use json::parse_json;
use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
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

/// The first line that differs, for a readable failure.
fn first_difference(ours: &str, reference: &str) -> String {
    for (n, (a, b)) in ours.lines().zip(reference.lines()).enumerate() {
        if a != b {
            return format!("line {}: ours {a:?}, reference {b:?}", n + 1);
        }
    }
    format!(
        "{} lines, the reference has {}",
        ours.lines().count(),
        reference.lines().count()
    )
}

#[test]
fn a_probe_sme_answers_is_byte_identical_to_the_reference() {
    let mut served = Vec::new();
    for name in [
        "h264_aac.mp4",
        "h264_aac_fmp4.mp4",
        "h264_aac.mkv",
        "av1_aac.mp4",
        "vp9_opus.webm",
        "mkv_multi.mkv",
        "mp4_bframes.mp4",
        "mp4_editlist.mp4",
        "mov_qt.mov",
        "tags.mp4",
        "tags.mkv",
        "tags_udta.mp4",
        "tags_late.mkv",
        "chapters.mkv",
        "chapters.mp4",
        "chapters_chpl.mp4",
    ] {
        let path = fixtures().join(name);
        let Ok(file) = std::fs::File::open(&path) else { continue };
        let Ok(result) = sme_media::probe_reader(file) else {
            continue;
        };
        let missing = missing_fields(&result, ALL);
        if !missing.is_empty() {
            eprintln!("{name}: left to ffprobe ({})", missing.join(", "));
            continue;
        }
        let size = std::fs::metadata(&path).expect("size").len();
        let ours = write_json(&result, ALL, InputFile { filename: name, size });
        assert!(
            ours == golden(name),
            "{name}: sme's answer differs from ffprobe's: {}",
            first_difference(&ours, &golden(name))
        );
        served.push(name);
    }
    eprintln!("served and byte-identical: {served:?}");
    assert!(!served.is_empty(), "no fixture is served");
}

/// a VUI chroma location FFmpeg has no name for (6, `scripts/corpus/make_chroma_loc_fixture.py`) is
/// "unspecified", which ffprobe leaves out; sme printed `"chroma_location": "unspecified"` before. The stream is served.
#[test]
fn an_unspecified_chroma_location_is_left_out_as_ffprobe_does() {
    let name = "h264_aac_chromaloc6.mp4";
    let path = fixtures().join(name);
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    assert_eq!(missing_fields(&result, ALL), Vec::<String>::new(), "served");
    let size = std::fs::metadata(&path).expect("size").len();
    let ours = write_json(&result, ALL, InputFile { filename: name, size });
    assert!(ours == golden(name), "{}", first_difference(&ours, &golden(name)));
}

/// Opus with channel mapping family 2 (ambisonics, `opus_ambi_f2.*`): ffprobe prints
/// "ambisonic 1"; now served and equals the reference golden.
#[test]
fn opus_with_mapping_family_2_is_served_and_equals_golden() {
    for name in ["opus_ambi_f2.mkv", "opus_ambi_f2.mp4"] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(
            missing_fields(&result, ALL),
            Vec::<String>::new(),
            "{name} must be served"
        );
        let size = std::fs::metadata(&path).expect("size").len();
        let ours = write_json(&result, ALL, InputFile { filename: name, size });
        assert_eq!(
            parse_json(&ours).expect("valid JSON"),
            parse_json(&golden(name)).expect("valid golden"),
            "{name}: parsed JSON differs from golden"
        );
    }
}

/// The probe-side filter: a track with `ContentEncodings` (mkvmerge's header stripping of AC-3, zlib) is left
/// to ffprobe, which undoes the encoding; the same files with the encoding removed are served (`h264_ac3.mkv`, `probe_json.rs`).
#[test]
fn matroska_tracks_with_content_encodings_are_left_to_ffprobe() {
    // The stripped AC-3 track is stream 1, the zlib-compressed H.264 track stream 0.
    for (name, encoded_stream) in [("h264_ac3_strip.mkv", 1), ("h264_zlib.mkv", 0)] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert!(
            missing_fields(&result, ALL).contains(&"streams.ffprobe_fields"),
            "{name} must not be served"
        );
        let encoded = result
            .streams
            .iter()
            .filter(|s| s.ffprobe_extra.is_none())
            .map(|s| s.index)
            .collect::<Vec<_>>();
        assert_eq!(
            encoded,
            [encoded_stream],
            "{name}: only the encoded track is left to ffprobe"
        );
    }
}
