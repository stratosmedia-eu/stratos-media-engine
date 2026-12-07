// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The CLI-01 vectors against the typed parser. The expected route is
//! only data here (S13 tests the decision): what the parser must do is accept every `handled` and `parse-ok` line and
//! refuse the lines the argument-edge-case file marks `fallback` (outside the subset or malformed).

mod common;

use common::{load_vectors, shell_split};
use sme_cli::args::{CommandLine, ParseError, Program, parse_fragment, parse_with_program};

/// Edge-case `fallback` lines that are well-formed arguments: the route decision (S13) refuses them, not the parser
/// (E20: `-i -`, standard input as input).
const ROUTE_LEVEL: &[&str] = &["E20"];

fn parse_vector(argv: &[String]) -> Result<CommandLine, ParseError> {
    match argv.first().map(String::as_str) {
        Some("ffmpeg" | "ffprobe") => parse_with_program(argv),
        // The edge-case file (E01–E20) lists argument lists without a program name, some of them only fragments.
        _ => parse_fragment(Program::Ffmpeg, argv),
    }
}

#[test]
fn vectors_load_all_files_with_known_routes() {
    let vectors = load_vectors();
    assert!(
        vectors.len() >= 80,
        "found {} vectors; the spec files may be missing",
        vectors.len()
    );
    let mut ids: Vec<_> = vectors.iter().map(|v| v.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), vectors.len(), "duplicate vector ids");
    for v in &vectors {
        assert!(
            ["handled", "fallback", "parse-ok"].contains(&v.route.as_str()),
            "{}: route {:?}",
            v.id,
            v.route
        );
    }
}

#[test]
fn vectors_handled_and_parse_ok_lines_parse() {
    for v in load_vectors()
        .iter()
        .filter(|v| v.route == "handled" || v.route == "parse-ok")
    {
        if let Err(err) = parse_vector(&v.argv) {
            panic!("{} ({}): expected to parse, got: {err}", v.id, v.source);
        }
    }
}

#[test]
fn vectors_edge_case_fallback_lines_are_refused() {
    let refused: Vec<_> = load_vectors()
        .iter()
        .filter(|v| v.source.ends_with("-4.md") && v.route == "fallback" && !ROUTE_LEVEL.contains(&v.id.as_str()))
        .map(|v| (v.id.clone(), parse_vector(&v.argv).is_err()))
        .collect();
    assert!(!refused.is_empty());
    for (id, is_err) in refused {
        assert!(is_err, "{id}: the parser accepted a line that must go to the fallback");
    }
}

#[test]
fn shell_split_handles_quotes_and_rejects_unbalanced() {
    assert_eq!(
        shell_split(r#"-i "a b" 'c d' e"#),
        Some(vec!["-i".into(), "a b".into(), "c d".into(), "e".into()])
    );
    assert_eq!(
        shell_split(r#"-vf subtitles=f='/a b.ass':x=1"#),
        Some(vec!["-vf".into(), "subtitles=f=/a b.ass:x=1".into()])
    );
    assert_eq!(shell_split("\"open"), None);
    assert_eq!(
        shell_split(r#"a "" b"#),
        Some(vec!["a".into(), String::new(), "b".into()])
    );
}

#[test]
fn vectors_route_decision_matches_the_expected_route_of_every_command_line() {
    use sme_cli::route::{Route, route_args};
    let mut checked = 0;
    for v in load_vectors() {
        if !matches!(v.argv.first().map(String::as_str), Some("ffmpeg" | "ffprobe")) {
            continue;
        }
        let route = route_args(&v.argv);
        // The vectors record the default build. The GPL build also routes Jellyfin's libx264 lines (VID-02b, VID-03),
        // so a libx264 vector that the default build leaves to the fallback may be handled there.
        let gpl_x264 = sme_cli::video_encode::LIBX264 && v.argv.iter().any(|a| a == "libx264");
        match (v.route.as_str(), &route) {
            ("handled", Route::Handled(_)) | ("fallback", Route::Fallback(_)) => {}
            ("fallback", Route::Handled(_)) if gpl_x264 => {}
            (expected, got) => panic!("{} ({}): expected {expected}, got {got:?}", v.id, v.source),
        }
        checked += 1;
    }
    assert!(checked >= 60, "only {checked} command lines checked");
}

#[test]
fn vectors_stdin_input_edge_case_is_refused_by_the_route() {
    use sme_cli::route::{FallbackReason, Route, decide};
    let v = load_vectors().into_iter().find(|v| v.id == "E20").expect("E20 exists");
    let command = parse_fragment(Program::Ffmpeg, &v.argv).expect("E20 is well-formed");
    assert!(matches!(
        decide(&command),
        Route::Fallback(FallbackReason::UnsupportedInput(_) | FallbackReason::WrongFileCount)
    ));
}

#[test]
fn vectors_parse_ok_edge_cases_never_become_handled() {
    use sme_cli::route::{Route, decide};
    // Fragments without a program name are not complete commands: whatever the parser accepts, the route must not
    // call them handled.
    for v in load_vectors().iter().filter(|v| v.source.ends_with("-4.md")) {
        if let Ok(command) = parse_fragment(Program::Ffmpeg, &v.argv) {
            assert!(
                matches!(decide(&command), Route::Fallback(_)),
                "{}: a fragment was handled",
                v.id
            );
        }
    }
}
