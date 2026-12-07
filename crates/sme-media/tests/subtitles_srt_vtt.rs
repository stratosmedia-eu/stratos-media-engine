// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The SRT and WebVTT readers and writers against the hand-written fixtures and their expected cues, the golden
//! subtitle extraction and conversion of the synthetic files, and the malformed cases S01 to S06, V01 and
//! V02 of `PROBE-05-06-malformed.md`.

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
use sme_media::subtitles::srt::{parse_srt, srt_cues_to_webvtt, write_srt};
use sme_media::subtitles::webvtt::{parse_webvtt, write_webvtt};
use sme_media::subtitles::{Cue, Subtitles};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json(path: &Path) -> Json {
    parse_json(&std::fs::read_to_string(path).expect("golden file")).expect("json")
}

/// `(start_ms, end_ms, text)` of the expected cues of a golden cue list.
fn expected(cues: &Json) -> Vec<(u64, u64, String)> {
    cues.arr()
        .iter()
        .map(|c| {
            (
                c.get("start_ms").num().expect("start") as u64,
                c.get("end_ms").num().expect("end") as u64,
                c.get("text").str().expect("text").to_owned(),
            )
        })
        .collect()
}

fn got(subtitles: &Subtitles) -> Vec<(u64, u64, String)> {
    subtitles
        .cues
        .iter()
        .map(|c| (c.start_ms, c.end_ms, c.text.clone()))
        .collect()
}

#[test]
fn parse_srt_fixture_with_bom_and_crlf_equals_the_expected_cues() {
    let lf = std::fs::read(fixtures().join("subtitles/bom_crlf.srt")).expect("fixture");
    assert_eq!(&lf[..3], &[0xEF, 0xBB, 0xBF], "the byte order mark is kept in git");
    // .gitattributes stores the file with LF; the test restores the CRLF the fixture is named for.
    let crlf = String::from_utf8(lf[3..].to_vec())
        .expect("utf-8")
        .replace('\n', "\r\n");
    let data = [&lf[..3], crlf.as_bytes()].concat();
    let golden = json(&repo().join("corpus/golden/fixtures-cues/bom_crlf.srt.cues.json"));
    for input in [&lf[..], &data[..]] {
        let parsed = parse_srt(input).expect("valid");
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(got(&parsed), expected(golden.get("expected").get("cues")));
    }
}

#[test]
fn parse_webvtt_fixture_equals_the_expected_cues_and_keeps_settings() {
    let data = std::fs::read(fixtures().join("subtitles/overlap.vtt")).expect("fixture");
    let golden = json(&repo().join("corpus/golden/fixtures-cues/overlap.vtt.cues.json"));
    let parsed = parse_webvtt(&data).expect("valid");
    assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    assert_eq!(got(&parsed), expected(golden.get("expected").get("cues")));
    assert_eq!(parsed.cues[0].identifier.as_deref(), Some("1"));
    assert_eq!(parsed.cues[1].settings.as_deref(), Some("align:start line:0"));
    assert_eq!(parsed.cues[5].settings.as_deref(), Some("position:50%"));
}

#[test]
fn srt_to_webvtt_equals_the_reference_output_byte_for_byte() {
    let srt = std::fs::read(repo().join("corpus/golden/subtitles/h264_srt/out.srt")).expect("golden srt");
    let reference =
        std::fs::read_to_string(repo().join("corpus/golden/subtitles-vtt/h264_srt.vtt")).expect("golden vtt");
    let cues = parse_srt(&srt).expect("valid");
    assert_eq!(write_webvtt(&cues.cues), reference);
    // And the SRT writer reproduces the reference's SRT.
    assert_eq!(write_srt(&cues.cues).as_bytes(), &srt[..]);
    // The reference WebVTT reads back to the same cues.
    assert_eq!(got(&parse_webvtt(reference.as_bytes()).expect("valid")), got(&cues));
}

#[test]
fn golden_cue_lists_equal_the_parsed_srt_and_webvtt() {
    let golden = json(&repo().join("corpus/golden/subtitles-cues/h264_srt.json"));
    let srt = std::fs::read(repo().join("corpus/golden/subtitles/h264_srt/out.srt")).expect("srt");
    let vtt = std::fs::read(repo().join("corpus/golden/subtitles-vtt/h264_srt.vtt")).expect("vtt");
    assert_eq!(
        got(&parse_srt(&srt).expect("valid")),
        expected(golden.get("sources").get("srt").get("cues"))
    );
    assert_eq!(
        got(&parse_webvtt(&vtt).expect("valid")),
        expected(golden.get("sources").get("webvtt").get("cues"))
    );
}

/// The 15-case set of `PROBE-05-06-malformed.md`, rebuilt in memory (the generated folder is git-ignored).
const GOOD_SRT: &str = "1\n00:00:00,500 --> 00:00:01,500\nHello\n\n2\n00:00:01,800 --> 00:00:02,800\nSecond\n";

#[test]
fn malformed_case_s01_valid_srt_is_clean() {
    let s = parse_srt(GOOD_SRT.as_bytes()).expect("valid");
    assert_eq!((s.cues.len(), s.warnings.len()), (2, 0));
}

#[test]
fn malformed_case_s02_srt_without_index_numbers_is_read_with_one_warning() {
    let s = parse_srt(GOOD_SRT.replace("1\n", "").replace("2\n", "").as_bytes()).expect("playable");
    assert_eq!(s.cues.len(), 2);
    assert_eq!(s.warnings.len(), 1, "one warning for the file, not one per cue");
    assert_eq!(s.warnings[0].reason, "cue without an index number");
}

#[test]
fn malformed_case_s03_end_before_start_drops_the_cue() {
    let s = parse_srt(GOOD_SRT.replace("00:00:01,500", "00:00:00,100").as_bytes()).expect("playable");
    assert_eq!((s.cues.len(), s.warnings.len()), (1, 1));
}

#[test]
fn malformed_case_s04_hours_99999_drops_the_cues() {
    let s = parse_srt(GOOD_SRT.replace("00:00:0", "99999:00:0").as_bytes()).expect("playable");
    assert_eq!((s.cues.len(), s.warnings.len()), (0, 2));
}

#[test]
fn malformed_case_s05_a_line_of_one_megabyte_is_malformed() {
    let mut data = GOOD_SRT.as_bytes().to_vec();
    data.extend(std::iter::repeat_n(b'x', 1_048_576));
    assert!(parse_srt(&data).is_err());
}

#[test]
fn malformed_case_s06_invalid_utf8_is_replaced() {
    let mut data = GOOD_SRT.as_bytes().to_vec();
    let at = data.windows(6).position(|w| w == b"Second").expect("text");
    data.splice(at..at, [0xFF, 0xFE, 0xC3, 0x28]);
    let s = parse_srt(&data).expect("playable");
    assert_eq!(s.cues.len(), 2);
    assert!(s.cues[1].text.contains('\u{FFFD}') && s.cues[1].text.ends_with("Second"));
    assert_eq!(s.warnings.len(), 1);
}

#[test]
fn malformed_case_v01_webvtt_without_the_signature_is_malformed_at_offset_zero() {
    let good = "WEBVTT\n\n00:00.500 --> 00:01.500\nHello\n";
    let malformed = parse_webvtt(good.replacen("WEBVTT\n", "", 1).as_bytes()).expect_err("V01");
    assert_eq!(malformed.offset, 0);
}

#[test]
fn malformed_case_v02_webvtt_cue_ending_before_it_starts_is_dropped_with_a_warning() {
    let good = "WEBVTT\n\n00:00.500 --> 00:01.500\nHello\n";
    let s = parse_webvtt(good.replace("00:01.500", "00:00.100").as_bytes()).expect("playable");
    assert_eq!((s.cues.len(), s.warnings.len()), (0, 1));
}

#[test]
fn edge_cases_convert_to_the_reference_webvtt_byte_for_byte() {
    let dir = fixtures().join("subtitles/edge");
    let golden = |name: &str| {
        std::fs::read_to_string(repo().join(format!("corpus/golden/fixtures-subtitles-edge/{name}.vtt")))
            .expect("golden")
    };
    for name in [
        "bom_utf8.srt",
        "crlf.srt",
        "hours_100.srt",
        "no_final_newline.srt",
        "overlap.srt",
        "tags.srt",
        "tags_more.srt",
    ] {
        let mut data = std::fs::read(dir.join(name)).expect("fixture");
        if name == "crlf.srt" {
            // .gitattributes stores LF; the golden was made from the CRLF text.
            data = String::from_utf8(data)
                .expect("utf-8")
                .replace('\n', "\r\n")
                .into_bytes();
        }
        let parsed = parse_srt(&data).expect("valid");
        let vtt = write_webvtt(&srt_cues_to_webvtt(&parsed.cues));
        assert_eq!(vtt, golden(name), "{name}");
    }
}

#[test]
fn malformed_set_from_disk_when_generated() {
    let dir = repo().join("corpus/media/text-malformed-h23");
    if !dir.is_dir() {
        eprintln!("skipped: {} is not generated (git-ignored)", dir.display());
        return;
    }
    for entry in std::fs::read_dir(&dir).expect("dir") {
        let path = entry.expect("entry").path();
        let data = std::fs::read(&path).expect("read");
        match path.extension().and_then(|e| e.to_str()) {
            Some("srt") => drop(parse_srt(&data)),
            Some("vtt") => drop(parse_webvtt(&data)),
            _ => {}
        }
    }
}

#[test]
fn write_then_parse_keeps_every_field_that_both_formats_hold() {
    let cues = vec![Cue {
        start_ms: 3_723_004,
        end_ms: 3_724_000,
        text: "<i>x</i>\nsecond".to_owned(),
        identifier: None,
        settings: None,
        style: None,
    }];
    assert_eq!(parse_srt(write_srt(&cues).as_bytes()).expect("valid").cues, cues);
    assert_eq!(parse_webvtt(write_webvtt(&cues).as_bytes()).expect("valid").cues, cues);
}

#[test]
fn every_truncation_and_byte_flip_of_the_fixtures_never_panics() {
    let srt = std::fs::read(fixtures().join("subtitles/bom_crlf.srt")).expect("fixture");
    let vtt = std::fs::read(fixtures().join("subtitles/overlap.vtt")).expect("fixture");
    for length in 0..=srt.len() {
        drop(parse_srt(&srt[..length]));
    }
    for length in 0..=vtt.len() {
        drop(parse_webvtt(&vtt[..length]));
    }
    for at in 0..srt.len() {
        let mut copy = srt.clone();
        copy[at] = 0xFF;
        drop(parse_srt(&copy));
    }
    for at in 0..vtt.len() {
        let mut copy = vtt.clone();
        copy[at] = 0x00;
        drop(parse_webvtt(&copy));
    }
}
