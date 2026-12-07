// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Chapters against the reference ffprobe: the Matroska `Chapters` element (`mkv_multi.mkv`, `chapters.mkv`), the
//! MP4 `chpl` box (`chapters_chpl.mp4`), and the MP4 chapter track, which the probe does not list and says so.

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

fn golden(name: &str) -> Json {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-ffprobe")
        .join(format!("{name}.json"));
    parse_json(&std::fs::read_to_string(path).expect("golden")).expect("JSON")
}

fn probe(name: &str) -> ProbeResult {
    let path: PathBuf = fixtures().join(name);
    probe_reader(std::fs::File::open(path).expect("fixture")).expect("probes")
}

/// Compares every chapter with the reference's: id, time base, start and end ticks, and tags.
fn assert_equals_reference(name: &str) {
    let result = probe(name);
    assert!(result.chapters_complete, "{name}: the chapters are complete");
    let reference = golden(name);
    let want = reference.get("chapters").arr();
    assert_eq!(result.chapters.len(), want.len(), "{name}: chapter count");
    for (ours, e) in result.chapters.iter().zip(want) {
        let at = format!("{name} chapter {}", ours.id);
        assert_eq!(Some(ours.id as f64), e.get("id").num(), "{at}: id");
        assert_eq!(
            Some(ours.time_base.to_string().as_str()),
            e.get("time_base").str(),
            "{at}: time_base"
        );
        assert_eq!(Some(ours.start as f64), e.get("start").num(), "{at}: start");
        assert_eq!(ours.end.map(|v| v as f64), e.get("end").num(), "{at}: end");
        let tags: Vec<(String, String)> = match e.get("tags") {
            Json::Obj(items) => items
                .iter()
                .map(|(k, v)| (k.clone(), v.str().expect("text").to_owned()))
                .collect(),
            _ => Vec::new(),
        };
        assert_eq!(ours.tags, tags, "{at}: tags");
    }
}

#[test]
fn matroska_chapters_equal_the_reference() {
    assert_equals_reference("chapters.mkv");
    assert_equals_reference("mkv_multi.mkv");
}

#[test]
fn mp4_chpl_chapters_equal_the_reference_including_the_ends_ffprobe_computes() {
    assert_equals_reference("chapters_chpl.mp4");
}

#[test]
fn an_mp4_chapter_track_is_not_listed_and_the_list_is_incomplete() {
    let result = probe("chapters.mp4");
    assert!(!result.chapters_complete);
}

#[test]
fn files_without_chapters_have_an_empty_complete_list() {
    for name in ["h264_aac.mp4", "h264_aac.mkv", "tags.mkv"] {
        let result = probe(name);
        assert!(result.chapters.is_empty() && result.chapters_complete, "{name}");
    }
}

#[test]
fn hostile_chapter_fixtures_never_panic() {
    for name in ["chapters.mkv", "chapters_chpl.mp4"] {
        let bytes = std::fs::read(fixtures().join(name)).expect("fixture");
        for len in 0..bytes.len() {
            let _ = probe_reader(std::io::Cursor::new(&bytes[..len]));
        }
        for at in 0..bytes.len() {
            let mut copy = bytes.clone();
            copy[at] ^= 0xFF;
            let _ = probe_reader(std::io::Cursor::new(&copy));
        }
    }
}
