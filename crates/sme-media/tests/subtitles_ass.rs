// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The ASS reader and the ASS to WebVTT conversion against the hand-written fixtures, their expected cues, the
//! reference build's WebVTT output for them (`tests/fixtures/subtitles/*.ass.vtt`) and the golden conversion of the
//! synthetic file.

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

use json::parse_json;
use paths::fixtures;
use sme_media::subtitles::ass::{ass_to_cues, parse_ass};
use sme_media::subtitles::webvtt::{parse_webvtt, write_webvtt};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("file exists")
}

#[test]
fn parse_ass_fixture_equals_the_expected_cues() {
    let file = parse_ass(&read(&fixtures().join("subtitles/styled.ass"))).expect("valid");
    assert!(file.warnings.is_empty(), "{:?}", file.warnings);
    let golden = parse_json(
        &std::fs::read_to_string(repo().join("corpus/golden/fixtures-cues/styled.ass.cues.json")).expect("golden"),
    )
    .expect("json");
    let expected = golden.get("expected").get("cues").arr();
    assert_eq!(file.events.len(), expected.len());
    for (i, (event, want)) in file.events.iter().zip(expected).enumerate() {
        assert_eq!(Some(event.start_ms as f64), want.get("start_ms").num(), "cue {i} start");
        assert_eq!(Some(event.end_ms as f64), want.get("end_ms").num(), "cue {i} end");
        assert_eq!(Some(event.style.as_str()), want.get("style").str(), "cue {i} style");
        assert_eq!(Some(event.text.as_str()), want.get("text").str(), "cue {i} text");
    }
    assert_eq!(file.events[5].layer, 1);
    assert_eq!(file.styles.len(), 2);
    assert!(file.styles[1].bold && !file.styles[1].italic);
}

#[test]
fn ass_to_webvtt_equals_the_reference_output_byte_for_byte() {
    for name in ["styled.ass", "rules.ass"] {
        let file = parse_ass(&read(&fixtures().join("subtitles").join(name))).expect("valid");
        let reference =
            String::from_utf8(read(&fixtures().join("subtitles").join(format!("{name}.vtt")))).expect("utf-8");
        assert_eq!(write_webvtt(&ass_to_cues(&file)), reference, "{name}");
        // And the reference file reads back to the converted cues.
        let back = parse_webvtt(reference.as_bytes()).expect("valid");
        let texts: Vec<_> = back.cues.iter().map(|c| c.text.clone()).collect();
        let ours: Vec<_> = ass_to_cues(&file).iter().map(|c| c.text.clone()).collect();
        assert_eq!(texts, ours, "{name}");
    }
}

#[test]
fn golden_ass_extraction_converts_to_the_golden_webvtt() {
    let ass = read(&repo().join("corpus/golden/subtitles/h264_ass/out.ass"));
    let reference =
        std::fs::read_to_string(repo().join("corpus/golden/subtitles-vtt/h264_ass.vtt")).expect("golden vtt");
    let file = parse_ass(&ass).expect("valid");
    assert_eq!(file.events.len(), 2);
    assert_eq!(write_webvtt(&ass_to_cues(&file)), reference);
    // The golden cue list has the raw text with its style.
    let golden = parse_json(
        &std::fs::read_to_string(repo().join("corpus/golden/subtitles-cues/h264_ass.json")).expect("golden"),
    )
    .expect("json");
    let want = golden.get("sources").get("ass").get("cues").arr();
    for (event, want) in file.events.iter().zip(want) {
        assert_eq!(Some(event.text.as_str()), want.get("text").str());
        assert_eq!(Some(event.style.as_str()), want.get("style").str());
        assert_eq!(Some(event.start_ms as f64), want.get("start_ms").num());
    }
}

#[test]
fn ass_edge_case_converts_to_the_reference_webvtt_byte_for_byte() {
    let file = parse_ass(&read(&fixtures().join("subtitles/edge/ass_override.ass"))).expect("valid");
    let golden = std::fs::read_to_string(repo().join("corpus/golden/fixtures-subtitles-edge/ass_override.ass.vtt"))
        .expect("golden");
    assert_eq!(write_webvtt(&ass_to_cues(&file)), golden);
}

#[test]
fn every_truncation_and_byte_flip_of_the_ass_fixtures_never_panics() {
    for name in ["styled.ass", "rules.ass"] {
        let data = read(&fixtures().join("subtitles").join(name));
        for length in 0..=data.len() {
            if let Ok(file) = parse_ass(&data[..length]) {
                drop(ass_to_cues(&file));
            }
        }
        for at in 0..data.len() {
            for value in [0x00, 0xFF, b'{', b'\\', b'}'] {
                let mut copy = data.clone();
                copy[at] = value;
                if let Ok(file) = parse_ass(&copy) {
                    drop(ass_to_cues(&file));
                }
            }
        }
    }
}

#[test]
fn malformed_case_a01_ass_without_events_has_no_events_and_a_warning() {
    let file = parse_ass(b"[Script Info]\nTitle: x\n\n[V4+ Styles]\nFormat: Name, Bold\nStyle: Default,0\n")
        .expect("playable");
    assert!(file.events.is_empty());
    assert_eq!(file.warnings.len(), 1);
    assert_eq!(file.warnings[0].reason, "no [Events] section");
    assert_eq!(file.styles.len(), 1);
}

#[test]
fn malformed_case_a02_a_dialogue_line_with_two_fields_is_dropped_with_a_warning() {
    let script = "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00\nDialogue: 0,0:00:02.00,0:00:03.00,Default,,0,0,0,,kept\n";
    let file = parse_ass(script.as_bytes()).expect("playable");
    assert_eq!(file.events.len(), 1);
    assert_eq!(file.events[0].text, "kept");
    assert_eq!(file.warnings.len(), 1);
    assert_eq!(file.warnings[0].line, 3);
}

#[test]
fn malformed_case_a03_a_text_field_of_one_megabyte_is_malformed_at_its_line() {
    let mut data = b"[Events]\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,".to_vec();
    data.extend(std::iter::repeat_n(b'x', 1_048_576));
    let malformed = parse_ass(&data).expect_err("A03");
    assert_eq!(malformed.offset, 9);
    assert!(malformed.reason.contains("longer than the limit"));
}

#[test]
fn ass_cues_carry_their_style_name() {
    let file = parse_ass(&read(&fixtures().join("subtitles/styled.ass"))).expect("valid");
    let styles: Vec<_> = ass_to_cues(&file)
        .iter()
        .map(|c| c.style.clone().unwrap_or_default())
        .collect();
    assert_eq!(styles, ["Default", "Top", "Default", "Top", "Default", "Default"]);
}

#[test]
fn webvtt_text_is_not_escaped_because_the_reference_does_not_escape() {
    // Decision `&` and `<` pass through as the reference build writes them (rules.ass line 3 and edge/tags_more.srt).
    let rules = parse_ass(&read(&fixtures().join("subtitles/rules.ass"))).expect("valid");
    let vtt = write_webvtt(&ass_to_cues(&rules));
    assert!(vtt.contains("red big & <tag> done"));
    assert!(!vtt.contains("&amp;") && !vtt.contains("&lt;"));
}
