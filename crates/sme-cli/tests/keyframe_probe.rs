// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! CLI-07: Jellyfin's keyframe probe (V13) is answered from the index, byte for byte as the reference ffprobe prints it
//! (`corpus/golden/keyframes-csv/`), and a file or command the index cannot answer exactly goes to the fallback.

use sme_cli::args::parse_with_program;
use sme_cli::keyframe_mode::{KeyframeAnswer, answer};
use sme_cli::route::{Family, Route, route_args};
use std::path::{Path, PathBuf};

const LINE: &str = "-fflags +genpts -v error -skip_frame nokey -show_entries format=duration -show_entries stream=duration \
                    -show_entries packet=pts_time,flags -select_streams v -of csv";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> String {
    root()
        .join("crates/sme-media/tests/fixtures")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

fn answer_for(path: &str) -> KeyframeAnswer {
    let mut full = vec!["ffprobe".to_owned()];
    full.extend(words(LINE));
    full.push(path.to_owned());
    answer(&parse_with_program(&full).expect("the line parses"))
}

fn route(extra: &str, path: &str) -> Route {
    let mut args = vec!["ffprobe".to_owned()];
    args.extend(words(LINE));
    args.extend(words(extra));
    args.push(path.to_owned());
    route_args(&args)
}

#[test]
fn keyframe_probe_prints_the_references_bytes_for_each_golden() {
    let dir = root().join("corpus/golden/keyframes-csv");
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).expect("the golden folder exists") {
        let name = entry.expect("entry").file_name().to_string_lossy().into_owned();
        let Some(fixture_name) = name.strip_suffix(".csv") else {
            continue;
        };
        let expected = std::fs::read_to_string(dir.join(&name)).expect("golden is text");
        match answer_for(&fixture(fixture_name)) {
            KeyframeAnswer::Csv(text) => assert_eq!(text, expected, "{fixture_name}"),
            KeyframeAnswer::Fallback(why) => panic!("{fixture_name} fell back: {why}"),
        }
        checked += 1;
    }
    assert!(checked >= 6, "at least six goldens, got {checked}");
}

#[test]
fn keyframe_probe_line_is_handled_for_mp4_and_mkv_only() {
    let family = Route::Handled(Family::KeyframeProbe);
    assert_eq!(route("", "a.mp4"), family);
    assert_eq!(route("", "/m/A.MKV"), family);
    assert!(matches!(route("", "a.avi"), Route::Fallback(_)));
}

#[test]
fn keyframe_probe_line_with_any_other_option_or_value_falls_back() {
    for extra in [
        "-show_streams",
        "-probesize 1000000",
        "-threads 0",
        "-show_entries stream=codec_name",
    ] {
        assert!(matches!(route(extra, "a.mp4"), Route::Fallback(_)), "{extra}");
    }
    let changed = LINE.replace("-skip_frame nokey", "-skip_frame noref");
    let args = words(&format!("ffprobe {changed} a.mp4"));
    assert!(matches!(route_args(&args), Route::Fallback(_)));
    let missing = LINE.replace("-select_streams v ", "");
    assert!(matches!(
        route_args(&words(&format!("ffprobe {missing} a.mp4"))),
        Route::Fallback(_)
    ));
}

#[test]
fn keyframe_probe_of_a_fragmented_mp4_goes_to_the_fallback() {
    assert!(matches!(
        answer_for(&fixture("frag_every_frame.mp4")),
        KeyframeAnswer::Fallback(_)
    ));
}

#[test]
fn keyframe_probe_of_an_audio_only_file_goes_to_the_fallback() {
    assert!(matches!(
        answer_for(&fixture("audio_only_aac44.m4a")),
        KeyframeAnswer::Fallback(_)
    ));
}

#[test]
fn keyframe_probe_of_a_missing_file_goes_to_the_fallback() {
    assert!(matches!(answer_for("/nonexistent/a.mp4"), KeyframeAnswer::Fallback(_)));
}
