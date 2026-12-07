// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Regressions for the subtitle readers: memory and work stay bounded by the input and the named limits
//! (security.md "Limits on everything", "No unbounded work").

use sme_media::limits::{MAX_ASS_STYLES, MAX_CUE_LINES};
use sme_media::subtitles::ass::{ass_to_cues, parse_ass};
use sme_media::subtitles::{srt::parse_srt, webvtt::parse_webvtt};

fn cue_text(lines: usize) -> String {
    "x\n".repeat(lines)
}

#[test]
fn parse_srt_cue_at_the_line_limit_reads_and_one_line_more_is_malformed() {
    let file = |lines| format!("1\n00:00:01,000 --> 00:00:02,000\n{}", cue_text(lines));
    let ok = parse_srt(file(MAX_CUE_LINES).as_bytes()).expect("at the limit");
    assert_eq!(ok.cues.len(), 1);
    let err = parse_srt(file(MAX_CUE_LINES + 1).as_bytes()).expect_err("over the limit");
    assert_eq!(err.reason, "cue with more lines than the limit");
}

#[test]
fn parse_webvtt_cue_at_the_line_limit_reads_and_one_line_more_is_malformed() {
    // The timing line is one of the block's lines.
    let file = |lines| format!("WEBVTT\n\n00:01.000 --> 00:02.000\n{}", cue_text(lines));
    let ok = parse_webvtt(file(MAX_CUE_LINES - 1).as_bytes()).expect("at the limit");
    assert_eq!(ok.cues.len(), 1);
    let err = parse_webvtt(file(MAX_CUE_LINES).as_bytes()).expect_err("over the limit");
    assert_eq!(err.reason, "cue with more lines than the limit");
}

#[test]
fn parse_webvtt_many_blocks_are_read_one_at_a_time() {
    // 100,000 two-line cues: every block is turned into a cue when it ends.
    let mut file = String::from("WEBVTT\n");
    for i in 0..100_000u64 {
        file.push_str(&format!(
            "\n00:00:{:02}.000 --> 00:00:{:02}.500\nline {i}\n",
            i % 60,
            i % 60
        ));
    }
    assert_eq!(parse_webvtt(file.as_bytes()).expect("valid").cues.len(), 100_000);
}

fn ass(styles: usize, events: usize, overrides_per_event: usize) -> String {
    let mut s = String::from("[Script Info]\n\n[V4+ Styles]\nFormat: Name, Bold, Italic, Underline\n");
    for i in 0..styles {
        s.push_str(&format!("Style: S{i},0,0,0\n"));
    }
    s.push_str("\n[Events]\nFormat: Layer, Start, End, Style, Text\n");
    let text: String = (0..overrides_per_event)
        .map(|i| format!("{{\\rS{}}}a", styles - 1 - i % 10))
        .collect();
    for _ in 0..events {
        s.push_str(&format!("Dialogue: 0,0:00:01.00,0:00:02.00,S{},{text}\n", styles - 1));
    }
    s
}

#[test]
fn parse_ass_styles_at_the_limit_read_and_one_more_is_malformed() {
    assert_eq!(
        parse_ass(ass(MAX_ASS_STYLES, 1, 1).as_bytes())
            .expect("at the limit")
            .styles
            .len(),
        MAX_ASS_STYLES
    );
    let err = parse_ass(ass(MAX_ASS_STYLES + 1, 1, 1).as_bytes()).expect_err("over the limit");
    assert_eq!(err.reason, "more styles than the limit");
}

#[test]
fn ass_to_cues_style_lookups_do_not_scan_every_style() {
    // 10,000 styles, 2,000 events with 300 `\r` resets each, all to styles at the end of the list: a search of the list
    // per lookup would compare names about 6·10^9 times.
    let file = parse_ass(ass(MAX_ASS_STYLES, 2_000, 300).as_bytes()).expect("valid");
    let cues = ass_to_cues(&file);
    assert_eq!(cues.len(), 2_000);
    assert!(
        cues.iter()
            .all(|c| c.text.chars().filter(|&ch| ch == 'a').count() == 300)
    );
}
