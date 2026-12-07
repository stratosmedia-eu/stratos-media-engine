// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! `r_frame_rate`, `avg_frame_rate`, `codec_tag` and `codec_tag_string` against the reference ffprobe: the full output
//! for the tiny fixtures (`corpus/golden/fixtures-ffprobe/`) and for the synthetic corpus (`corpus/golden/probe/`, the files
//! from `corpus/media/synthetic/` when generated). A frame rate the probe states must equal the reference's; where the
//! reference only guesses it (a fragmented MP4's `r_frame_rate`) the probe states nothing.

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
use sme_media::probe::{Rational, StreamKind};
use sme_media::probe_reader;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json(path: &Path) -> Json {
    parse_json(&std::fs::read_to_string(path).expect("golden committed")).expect("valid JSON")
}

fn rate(text: &str) -> Rational {
    let (num, den) = text.split_once('/').expect("a/b");
    Rational {
        num: num.parse().expect("number"),
        den: den.parse().expect("number"),
    }
}

/// Compares every stream of `file` with the reference stream of the same index; returns the number of video rates compared.
fn compare(name: &str, file: &Path, reference: &Json) -> (usize, usize) {
    let result = probe_reader(std::fs::File::open(file).expect("media")).expect("probes");
    let (mut stated, mut unstated) = (0, 0);
    for stream in &result.streams {
        let Some(e) = reference
            .get("streams")
            .arr()
            .iter()
            .find(|e| e.get("index").num() == Some(stream.index as f64))
        else {
            panic!("{name}: no reference stream {}", stream.index);
        };
        let at = format!("{name} stream {}", stream.index);
        assert_eq!(
            Some(stream.codec_tag_string().as_str()),
            e.get("codec_tag_string").str(),
            "{at} codec_tag_string"
        );
        let tag = format!("0x{:04x}", stream.codec_tag);
        assert_eq!(Some(tag.as_str()), e.get("codec_tag").str(), "{at} codec_tag");
        for (ours, key) in [
            (stream.r_frame_rate, "r_frame_rate"),
            (stream.avg_frame_rate, "avg_frame_rate"),
        ] {
            match ours {
                Some(found) => {
                    let want = rate(e.get(key).str().expect("rate text"));
                    assert_eq!((found.num, found.den), (want.num, want.den), "{at} {key}");
                    if stream.kind == StreamKind::Video {
                        stated += 1;
                    }
                }
                None => {
                    assert_eq!(stream.kind, StreamKind::Video, "{at}: only video can be unstated");
                    unstated += 1;
                }
            }
        }
    }
    (stated, unstated)
}

#[test]
fn tiny_fixtures_equal_the_reference_where_the_probe_states_a_rate() {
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
        let (stated, unstated) = compare(name, &fixtures().join(name), &reference);
        totals = (totals.0 + stated, totals.1 + unstated);
    }
    // 7 progressive or Matroska video streams state both rates; the fragmented MP4 states its average only.
    assert_eq!(totals, (15, 1));
}

#[test]
fn fragmented_mp4_states_the_average_from_all_samples_and_not_the_guessed_real_rate() {
    let result =
        probe_reader(std::fs::File::open(fixtures().join("h264_aac_fmp4.mp4")).expect("fixture")).expect("probes");
    let video = &result.streams[0];
    assert_eq!(
        video.avg_frame_rate.map(|r| r.to_string()).as_deref(),
        Some("20480/3359")
    );
    assert_eq!(video.r_frame_rate, None);
    assert_eq!(
        result.streams[1].r_frame_rate.map(|r| r.to_string()).as_deref(),
        Some("0/0")
    );
}

#[test]
fn synthetic_corpus_equals_the_reference_where_the_probe_states_a_rate() {
    let media = repo().join("corpus/media/synthetic");
    let generated = std::fs::read_to_string(media.join("generated.json")).unwrap_or_default();
    let Some(manifest) = parse_json(&generated) else {
        eprintln!("skipped: corpus/media/synthetic is not generated");
        return;
    };
    let Json::Obj(items) = manifest.get("items") else {
        return;
    };
    let (mut compared, mut stated) = (0, 0);
    for (id, item) in items {
        let Some(file) = item.get("file").str() else { continue };
        let path = media.join(file);
        let golden = repo().join(format!("corpus/golden/probe/{id}.json"));
        if !path.is_file() || !golden.is_file() || file.ends_with(".ts") || file.ends_with(".flac") {
            continue; // no reader for MPEG-TS and FLAC yet
        }
        let (s, _) = compare(id, &path, &json(&golden));
        stated += s;
        compared += 1;
    }
    eprintln!("compared {compared} synthetic files, {stated} frame rates stated and equal");
    assert!(compared >= 10 || compared == 0);
}
