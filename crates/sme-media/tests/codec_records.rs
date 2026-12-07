// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Profile, level, pixel format, `is_avc`, `nal_length_size` and `bits_per_raw_sample`, read from the codec
//! configuration records of both containers, against the reference ffprobe's full output: the tiny fixtures
//! (`corpus/golden/fixtures-ffprobe/`) and the synthetic corpus (`corpus/golden/probe/`, when the media is generated).

#[path = "common/json.rs"]
mod json;
#[path = "common/json_arr.rs"]
mod json_arr;
#[path = "common/json_get.rs"]
mod json_get;
#[path = "common/json_num.rs"]
mod json_num;
#[path = "common/paths.rs"]
mod paths;

use json::{Json, parse_json};
use paths::fixtures;
use sme_media::codec::CodecId;
use sme_media::probe::StreamKind;
use sme_media::probe_reader;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json(path: &Path) -> Json {
    parse_json(&std::fs::read_to_string(path).expect("golden committed")).expect("valid JSON")
}

/// Compares the record-derived fields of every stream; returns (video streams fully stated, streams with a gap).
fn compare(name: &str, file: &Path, reference: &Json) -> (usize, usize) {
    let result = probe_reader(std::fs::File::open(file).expect("media")).expect("probes");
    let (mut complete, mut gaps) = (0, 0);
    for stream in &result.streams {
        let Some(e) = reference
            .get("streams")
            .arr()
            .iter()
            .find(|e| e.get("index").num() == Some(stream.index as f64))
        else {
            continue; // attachment streams are not in the model
        };
        let at = format!("{name} stream {}", stream.index);
        // Whatever the probe states must equal the reference; what it leaves out is counted.
        if let Some(profile) = &stream.profile {
            assert_eq!(Some(profile.as_str()), e.get("profile").str(), "{at} profile");
        }
        if let Some(pix_fmt) = &stream.pix_fmt {
            assert_eq!(Some(pix_fmt.as_str()), e.get("pix_fmt").str(), "{at} pix_fmt");
        }
        if let Some(level) = stream.level {
            assert_eq!(Some(f64::from(level)), e.get("level").num(), "{at} level");
        }
        if let Some(size) = stream.nal_length_size {
            assert_eq!(e.get("is_avc").str(), Some("true"), "{at} is_avc");
            assert_eq!(
                Some(size.to_string().as_str()),
                e.get("nal_length_size").str(),
                "{at} nal_length_size"
            );
        }
        if let Some(bits) = stream.bits_per_raw_sample {
            assert_eq!(
                Some(bits.to_string().as_str()),
                e.get("bits_per_raw_sample").str(),
                "{at} bits_per_raw_sample"
            );
        }
        if stream.kind == StreamKind::Video {
            let h264 = stream.codec == CodecId::H264;
            let stated = stream.profile.is_some()
                && stream.pix_fmt.is_some()
                && stream.level.is_some()
                && (!h264 || (stream.nal_length_size.is_some() && stream.bits_per_raw_sample.is_some()));
            if stated {
                complete += 1;
            } else {
                gaps += 1;
            }
        }
        if stream.kind == StreamKind::Audio && stream.codec == CodecId::Aac {
            assert_eq!(stream.profile.as_deref(), e.get("profile").str(), "{at} AAC profile");
        }
    }
    (complete, gaps)
}

#[test]
fn tiny_fixtures_equal_the_reference_for_both_containers() {
    let mut totals = (0, 0);
    for name in [
        "h264_aac.mp4",
        "h264_aac_fmp4.mp4",
        "h264_aac.mkv",
        "vp9_opus.webm",
        "mkv_multi.mkv",
        "mp4_bframes.mp4",
        "mp4_editlist.mp4",
        "mov_qt.mov",
    ] {
        let reference = json(&repo().join(format!("corpus/golden/fixtures-ffprobe/{name}.json")));
        let (complete, gaps) = compare(name, &fixtures().join(name), &reference);
        totals = (totals.0 + complete, totals.1 + gaps);
    }
    // Seven H.264 streams are complete (MP4 and Matroska alike); VP9 has no record (profile and level are in the bitstream).
    assert_eq!(totals, (7, 1));
}

#[test]
fn matroska_h264_reads_the_same_record_as_mp4() {
    let mkv = probe_reader(std::fs::File::open(fixtures().join("h264_aac.mkv")).expect("fixture")).expect("probes");
    let mp4 = probe_reader(std::fs::File::open(fixtures().join("h264_aac.mp4")).expect("fixture")).expect("probes");
    let (a, b) = (&mkv.streams[0], &mp4.streams[0]);
    assert_eq!(
        (
            &a.profile,
            a.level,
            &a.pix_fmt,
            a.nal_length_size,
            a.bits_per_raw_sample
        ),
        (
            &b.profile,
            b.level,
            &b.pix_fmt,
            b.nal_length_size,
            b.bits_per_raw_sample
        )
    );
    assert_eq!(a.profile.as_deref(), Some("High"));
    assert_eq!(
        mkv.streams[1].profile.as_deref(),
        Some("LC"),
        "AAC profile from the AudioSpecificConfig"
    );
}

#[test]
fn synthetic_corpus_equals_the_reference_where_the_probe_states_a_value() {
    let media = repo().join("corpus/media/synthetic");
    let generated = std::fs::read_to_string(media.join("generated.json")).unwrap_or_default();
    let Some(manifest) = parse_json(&generated) else {
        eprintln!("skipped: corpus/media/synthetic is not generated");
        return;
    };
    let Json::Obj(items) = manifest.get("items") else {
        return;
    };
    let (mut compared, mut complete, mut gaps) = (0, 0, 0);
    for (id, item) in items {
        let Some(file) = item.get("file").str() else { continue };
        let path = media.join(file);
        let golden = repo().join(format!("corpus/golden/probe/{id}.json"));
        if !path.is_file() || !golden.is_file() || file.ends_with(".ts") || file.ends_with(".flac") {
            continue;
        }
        let (c, g) = compare(id, &path, &json(&golden));
        complete += c;
        gaps += g;
        compared += 1;
    }
    eprintln!(
        "compared {compared} synthetic files: {complete} video streams fully stated by their records, {gaps} with gaps"
    );
    assert!(compared == 0 || compared >= 10);
    assert_eq!(
        gaps, 0,
        "every synthetic video stream has a record that states everything ffprobe prints"
    );
}
