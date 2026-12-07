// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! A4: the RealText reader against the reference. Each `tests/fixtures/realtext/<name>.rt` (written by hand) has a
//! `<name>.expected` made by a script from jellyfin-ffmpeg 8.1.3-1: `P,<pts>,<duration>,<size>,<pos>`
//! lines from `ffprobe -f realtext -show_packets` (time base 1/100, `N/A` as ffprobe prints it) and
//! `A,<start>,<end>,<text>` lines from the dialogue of `ffmpeg -f realtext -i <name>.rt -f ass`.

use sme_media::subtitles::realtext;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/realtext")
}

/// ASS time as the reference's ASS muxer writes it (C truncating division, clamped from 10 hours on).
fn ass_time(cs: i64) -> String {
    let (hh, mm, ss, cc) = (cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100);
    if hh > 9 {
        return "9:59:59.99".to_owned();
    }
    format!("{hh}:{mm:02}:{ss:02}.{cc:02}")
}

fn render(subs: &realtext::RealTextSubtitles) -> String {
    let na = |v: i64, none: i64| if v == none { "N/A".to_owned() } else { v.to_string() };
    let mut packets = String::new();
    let mut events = String::new();
    for cue in &subs.cues {
        packets += &format!(
            "P,{},{},{},{}\n",
            cue.start_cs,
            na(cue.duration_cs, 0),
            cue.text.len(),
            na(cue.pos, -1)
        );
        events += &format!(
            "A,{},{},{}\n",
            ass_time(cue.start_cs),
            ass_time(cue.start_cs.saturating_add(cue.duration_cs)),
            String::from_utf8_lossy(&cue.ass_text)
        );
    }
    packets + &events
}

#[test]
fn parse_fixtures_equal_reference_packets_and_ass_events() {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir())
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "rt"))
        .collect();
    names.sort();
    assert!(names.len() >= 13, "fixtures present");
    for path in names {
        let data = std::fs::read(&path).expect("fixture");
        let expected = std::fs::read_to_string(path.with_extension("expected")).expect("expected file");
        let subs = realtext::parse(&data).expect("reference reads every fixture");
        assert_eq!(render(&subs), expected, "{}", path.display());
    }
}

#[test]
fn parse_window_tag_is_the_header_and_its_duration_the_default() {
    let subs = realtext::parse(b"<window duration=\"2.5\">\n<time begin=\"1\"/>a").expect("valid");
    assert_eq!(subs.header.as_deref(), Some(&b"<window duration=\"2.5\">"[..]));
    let cue = subs.cues.iter().find(|c| c.start_cs == 100).expect("event");
    assert_eq!(cue.duration_cs, 205);
}

#[test]
fn parse_second_window_is_malformed() {
    assert!(realtext::parse(b"<window>\n<time begin=\"1\"/>a\n<window>").is_err());
}

#[test]
fn parse_utf16_is_refused() {
    assert!(realtext::parse(&[0xFF, 0xFE, b'<', 0]).is_err());
}

#[test]
fn parse_truncated_fixture_prefixes_never_fail_or_panic() {
    let data = std::fs::read(dir().join("01_basic.rt")).expect("fixture");
    for len in 0..=data.len() {
        let subs = realtext::parse(data.get(..len).unwrap_or_default()).expect("a prefix is still a RealText file");
        assert!(subs.cues.len() <= 4);
    }
}

#[test]
fn probe_needs_window_at_the_start() {
    assert!(realtext::probe(b"<WiNdOw duration=\"1\">"));
    assert!(realtext::probe(b"\xef\xbb\xbf<window>"));
    assert!(!realtext::probe(b" <window>"));
    assert!(!realtext::probe(b"<windo"));
}

#[test]
fn event_to_ass_drops_tags_and_collapses_space() {
    assert_eq!(
        realtext::event_to_ass(b"<time begin=\"1\"/>  a <b>b</b>\n<br/>c <BR>d"),
        b"a b \\Nc \\Nd".to_vec()
    );
    assert_eq!(realtext::event_to_ass(b"x <unterminated"), b"x ".to_vec());
    assert_eq!(realtext::event_to_ass(b"a\0b"), b"a".to_vec());
}

proptest::proptest! {
    #[test]
    fn parse_random_bytes_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
        if let Ok(subs) = realtext::parse(&bytes) {
            // The queue's sort: by start, then by position.
            proptest::prop_assert!(subs.cues.windows(2).all(|w| (w[0].start_cs, w[0].pos) <= (w[1].start_cs, w[1].pos)));
        }
    }

    #[test]
    fn parse_markup_soup_never_panics(parts in proptest::collection::vec(proptest::sample::select(vec![
        "<window duration=\"3\">", "<time begin=\"1\" end=\"2\"/>", "<time begin=\"-1\"/>", "<br/>", "<", ">",
        "text ", "\n", "\0", "<time begin=\"99999999999999999999\"/>", "1:2:3.4", "\"",
    ]), 0..64)) {
        let data: Vec<u8> = parts.concat().into_bytes();
        let _ = realtext::parse(&data);
        let _ = realtext::event_to_ass(&data);
    }
}
