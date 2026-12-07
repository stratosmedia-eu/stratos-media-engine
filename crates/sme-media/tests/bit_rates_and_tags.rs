// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Stream `bit_rate` and `nb_frames`, the stream and file tags and the file's `start_time` against the reference
//! ffprobe: the full output for the tiny fixtures (`corpus/golden/fixtures-ffprobe/`) and for the synthetic corpus
//! (`corpus/golden/probe/`, the files from `corpus/media/synthetic/` when generated). A value the probe states must equal
//! the reference's; a tag list the probe calls complete must equal the reference's in content and order, an incomplete one
//! must be an ordered part of it.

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
use sme_media::probe::{ProbeResult, probe_reader};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json(path: &Path) -> Json {
    parse_json(&std::fs::read_to_string(path).expect("golden committed")).expect("valid JSON")
}

fn pairs(tags: &Json) -> Vec<(String, String)> {
    match tags {
        Json::Obj(items) => items
            .iter()
            .map(|(k, v)| (k.clone(), v.str().expect("tag text").to_owned()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Our tags in the order the writer prints them.
fn stream_tags(language: Option<&str>, tags: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = tags.iter().filter(|(k, _)| k == "creation_time").cloned().collect();
    if let Some(language) = language {
        out.push(("language".to_owned(), language.to_owned()));
    }
    out.extend(tags.iter().filter(|(k, _)| k != "creation_time").cloned());
    out
}

fn assert_tags(at: &str, ours: &[(String, String)], complete: bool, reference: &[(String, String)]) {
    if complete {
        assert_eq!(ours, reference, "{at}: tags");
    } else {
        let mut rest = reference.iter();
        for tag in ours {
            assert!(
                rest.any(|r| r == tag),
                "{at}: tag {tag:?} is not in the reference {reference:?}"
            );
        }
    }
}

/// Compares everything T18 adds; returns (bit rates compared, tag lists complete, tag lists incomplete).
fn compare(name: &str, result: &ProbeResult, reference: &Json) -> (usize, usize, usize) {
    let (mut rates, mut complete, mut incomplete) = (0, 0, 0);
    let format = reference.get("format");
    if let Some(start) = result.format.start_time {
        assert_eq!(
            start.ffprobe_seconds().as_deref(),
            format.get("start_time").str(),
            "{name}: format start_time"
        );
    }
    let ours = &result.format.tags;
    assert_tags(
        &format!("{name} format"),
        ours,
        result.format.tags_complete,
        &pairs(format.get("tags")),
    );
    if result.format.tags_complete {
        complete += 1;
    } else {
        incomplete += 1;
    }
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
        let want_rate = e.get("bit_rate").str().map(|t| t.parse::<u64>().expect("number"));
        if stream.bit_rate_unstated_is_exact() {
            assert_eq!(stream.bit_rate, want_rate, "{at}: bit_rate");
            rates += usize::from(want_rate.is_some());
        }
        let want_frames = e.get("nb_frames").str().map(|t| t.parse::<u64>().expect("number"));
        assert_eq!(stream.nb_frames, want_frames, "{at}: nb_frames");
        let ours = stream_tags(stream.language.as_deref(), &stream.tags);
        assert_tags(&at, &ours, stream.tags_complete, &pairs(e.get("tags")));
        if stream.tags_complete {
            complete += 1;
        } else {
            incomplete += 1;
        }
    }
    (rates, complete, incomplete)
}

#[test]
fn tiny_fixtures_equal_the_reference_for_bit_rates_frame_counts_and_tags() {
    let mut totals = (0, 0, 0);
    for name in [
        "h264_aac.mp4",
        "h264_aac_fmp4.mp4",
        "h264_aac.mkv",
        "vp9_opus.webm",
        "mkv_multi.mkv",
        "mp4_bframes.mp4",
        "mp4_editlist.mp4",
        "mov_qt.mov",
        // `mdhd` is longer than the `stts` total (the muxer's edit-list padding): the rate uses the shorter.
        "h264_aac_bf_44k_copy.mp4",
        "tags.mp4",
        "tags.mkv",
        "tags_udta.mp4",
        "tags_late.mkv",
    ] {
        let reference = json(&repo().join(format!("corpus/golden/fixtures-ffprobe/{name}.json")));
        let result = probe_reader(std::fs::File::open(fixtures().join(name)).expect("fixture")).expect("probes");
        let (a, b, c) = compare(name, &result, &reference);
        totals = (totals.0 + a, totals.1 + b, totals.2 + c);
    }
    // Every tag list of the fixtures is understood (13 file lists, 29 stream lists: `mkv_multi.mkv`'s attachment stream
    // counts since, `h264_aac_bf_44k_copy.mp4` since); bit rates: 2 for each of the 8 MP4 and MOV files.
    assert_eq!(totals, (16, 42, 0));
}

#[test]
fn bit_rates_follow_the_stream_sizes_over_the_media_duration() {
    let file = |name: &str| probe_reader(std::fs::File::open(fixtures().join(name)).expect("fixture")).expect("probes");
    let progressive = file("h264_aac.mp4");
    assert_eq!(progressive.streams[0].bit_rate, Some(53400));
    assert_eq!(progressive.streams[1].bit_rate, Some(27707));
    assert_eq!(progressive.streams[0].nb_frames, Some(2));
    assert_eq!(progressive.streams[1].nb_frames, Some(3));
    // A fragmented file adds the bytes of all fragments; it has no frame count.
    let fragmented = file("h264_aac_fmp4.mp4");
    assert_eq!(fragmented.streams[0].bit_rate, Some(32558));
    assert_eq!(fragmented.streams[0].nb_frames, None);
    // Matroska states neither.
    assert_eq!(file("h264_aac.mkv").streams[0].bit_rate, None);
}

#[test]
fn start_time_is_stated_only_where_the_edit_list_makes_it_certain() {
    let file = |name: &str| probe_reader(std::fs::File::open(fixtures().join(name)).expect("fixture")).expect("probes");
    // No edit list and no composition offset.
    assert_eq!(
        file("h264_aac.mp4")
            .format
            .start_time
            .and_then(|t| t.ffprobe_seconds())
            .as_deref(),
        Some("0.000000")
    );
    // Fragmented files read their start time from the first sample of the fragments.
    assert_eq!(
        file("h264_aac_fmp4.mp4")
            .format
            .start_time
            .and_then(|t| t.ffprobe_seconds())
            .as_deref(),
        Some("0.000000")
    );
    // Matroska: the earliest first block of the streams, read from the first cluster.
    assert_eq!(
        file("h264_aac.mkv")
            .format
            .start_time
            .and_then(|t| t.ffprobe_seconds())
            .as_deref(),
        Some("0.000000")
    );
}

#[test]
fn synthetic_corpus_equals_the_reference_for_bit_rates_frame_counts_and_tags() {
    let media = repo().join("corpus/media/synthetic");
    let generated = std::fs::read_to_string(media.join("generated.json")).unwrap_or_default();
    let Some(manifest) = parse_json(&generated) else {
        eprintln!("skipped: corpus/media/synthetic is not generated");
        return;
    };
    let Json::Obj(items) = manifest.get("items") else {
        return;
    };
    let (mut compared, mut totals) = (0, (0, 0, 0));
    for (id, item) in items {
        let Some(file) = item.get("file").str() else { continue };
        let path = media.join(file);
        let golden = repo().join(format!("corpus/golden/probe/{id}.json"));
        if !path.is_file() || !golden.is_file() || file.ends_with(".ts") || file.ends_with(".flac") {
            continue; // no reader for MPEG-TS and FLAC yet
        }
        let Ok(result) = probe_reader(std::fs::File::open(&path).expect("media")) else {
            continue; // a file the probes reject has its own tests
        };
        let (a, b, c) = compare(id, &result, &json(&golden));
        totals = (totals.0 + a, totals.1 + b, totals.2 + c);
        compared += 1;
    }
    eprintln!("compared {compared} synthetic files: {totals:?} (bit rates, complete tag lists, incomplete ones)");
    assert!(compared >= 10 || compared == 0);
}

/// The first-sample time of every MP4 track the probe states equals the reference's stream `start_time`; the format's
/// `start_time` is the lowest of them.
fn assert_starts(name: &str, file: &Path, reference: &Json) -> usize {
    use sme_media::mp4::probe::probe_detailed;
    use sme_media::source::ReaderSource;
    let Ok(mut source) = ReaderSource::new(std::fs::File::open(file).expect("media")) else {
        return 0;
    };
    let Ok(probe) = probe_detailed(&mut source) else {
        return 0;
    };
    let mut stated = 0;
    for (stream, track) in probe.probe.streams.iter().zip(&probe.tracks) {
        let Some(start) = track.start else { continue };
        let e = reference
            .get("streams")
            .arr()
            .iter()
            .find(|e| e.get("index").num() == Some(stream.index as f64))
            .unwrap_or_else(|| panic!("{name}: no reference stream {}", stream.index));
        assert_eq!(
            start.ffprobe_seconds().as_deref(),
            e.get("start_time").str(),
            "{name} stream {}: start_time",
            stream.index
        );
        stated += 1;
    }
    stated
}

#[test]
fn mp4_track_starts_equal_the_reference_where_the_edit_list_makes_them_certain() {
    let mut stated = 0;
    for name in [
        "h264_aac.mp4",
        "mp4_bframes.mp4",
        "mp4_editlist.mp4",
        "mov_qt.mov",
        "tags.mp4",
    ] {
        let reference = json(&repo().join(format!("corpus/golden/fixtures-ffprobe/{name}.json")));
        stated += assert_starts(name, &fixtures().join(name), &reference);
    }
    let media = repo().join("corpus/media/synthetic");
    if let Some(Json::Obj(items)) =
        parse_json(&std::fs::read_to_string(media.join("generated.json")).unwrap_or_default())
            .map(|m| m.get("items").clone())
    {
        for (id, item) in items {
            let Some(file) = item.get("file").str() else { continue };
            let golden = repo().join(format!("corpus/golden/probe/{id}.json"));
            if (file.ends_with(".mp4") || file.ends_with(".m4a") || file.ends_with(".mov")) && golden.is_file() {
                stated += assert_starts(&id, &media.join(file), &json(&golden));
            }
        }
    }
    eprintln!("{stated} track starts stated and equal");
    assert!(stated >= 5);
}
