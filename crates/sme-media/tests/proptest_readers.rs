// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Random and mutated input for every reader of the crate: the MP4 box walker and probe, the EBML walker and Matroska
//! probe, and the SRT, WebVTT and ASS readers. Whatever the bytes, a reader returns a result (never a panic, never an I/O
//! error from a memory source), returns (the hang guard of `timed` is the only time limit), and an `Ok` result keeps its promises (every
//! box or element inside the file, nesting within the limit, cue times ordered and within the limit).

#[path = "common/paths.rs"]
mod paths;

use proptest::prelude::*;
use sme_media::limits::{MAX_CONTAINER_DEPTH, MAX_SUBTITLE_CUES};
use sme_media::malformed::Error;
use sme_media::matroska::{ebml, probe as mkv};
use sme_media::mp4::{boxes, probe as mp4};
use sme_media::source::SliceSource;
use sme_media::subtitles::ass::{ass_to_cues, parse_ass, webvtt_text};
use sme_media::subtitles::srt::parse_srt;
use sme_media::subtitles::webvtt::parse_webvtt;
use sme_media::subtitles::{MAX_CUE_TIME_MS, Subtitles};
use std::time::Duration;

/// One call of a reader may take this long on inputs of a few KiB; real time is milliseconds.
/// How long a call may run before the watchdog calls it a hang (far above any real run, even at a load of 100).
const HANG_GUARD: Duration = Duration::from_secs(300);

fn config() -> ProptestConfig {
    ProptestConfig::with_cases(600)
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(paths::fixtures().join(name)).expect("fixture exists")
}

/// A fixture with up to 12 bytes replaced and an optional cut: the "almost valid file" a flipped bit or a truncated
/// download leaves.
fn mutated(name: &'static str) -> impl Strategy<Value = Vec<u8>> {
    let data = fixture(name);
    let len = data.len();
    (
        proptest::collection::vec((0..len, any::<u8>()), 0..12),
        proptest::option::of(0..=len),
    )
        .prop_map(move |(edits, cut)| {
            let mut copy = data.clone();
            for (at, value) in edits {
                copy[at] = value;
            }
            if let Some(cut) = cut {
                copy.truncate(cut);
            }
            copy
        })
}

fn bytes() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 0..2048)
}

/// Runs `f` under a hang guard: a watchdog thread aborts the process if `f` has not returned after [`HANG_GUARD`]. No case
/// is judged by how long it took (a loaded machine made a passing case "fail" on time alone, and proptest then saved it as a
/// regression); only a call that never returns is an error, and then nothing else could report it.
fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let name = what.to_owned();
    let guard = std::thread::spawn(move || {
        if wait.recv_timeout(HANG_GUARD) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            eprintln!("{name}: no result after {HANG_GUARD:?}: a hang");
            std::process::abort();
        }
    });
    let out = f();
    let _ = done.send(());
    let _ = guard.join();
    out
}

/// Panics on an I/O error: a memory source cannot have one.
fn check<T>(result: Result<T, Error>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(Error::Malformed(_) | Error::Unsupported(_)) => None,
        Err(Error::Io(e)) => panic!("memory source gave an I/O error: {e}"),
    }
}

fn assert_boxes_sane(data: &[u8]) {
    if let Some(nodes) = check(timed("mp4 walk", || boxes::walk(&mut SliceSource::new(data)))) {
        for (i, node) in nodes.iter().enumerate() {
            assert!(node.header.end() <= data.len() as u64, "box past the end");
            assert!(node.depth < MAX_CONTAINER_DEPTH + 1);
            assert!(node.parent.is_none_or(|p| p < i), "parent before child");
        }
        let _ = check(timed("mp4 fragment_samples", || {
            sme_media::mp4::fragment_samples::read_all_fragment_samples(&mut SliceSource::new(data), &nodes)
        }));
    }
    drop(check(timed("mp4 probe", || mp4::probe(&mut SliceSource::new(data)))));
}

fn assert_elements_sane(data: &[u8]) {
    if let Some(nodes) = check(timed("ebml walk", || ebml::walk(&mut SliceSource::new(data)))) {
        for (i, node) in nodes.iter().enumerate() {
            assert!(node.header.end() <= data.len() as u64, "element past the end");
            assert!(node.depth < MAX_CONTAINER_DEPTH + 1);
            assert!(node.parent.is_none_or(|p| p < i));
        }
    }
    drop(check(timed("matroska probe", || {
        mkv::probe_detailed(&mut SliceSource::new(data))
    })));
}

fn assert_cues_sane(parsed: &Subtitles) {
    assert!(parsed.cues.len() <= MAX_SUBTITLE_CUES);
    for cue in &parsed.cues {
        assert!(cue.start_ms <= cue.end_ms, "cue ends before it starts");
        assert!(cue.end_ms <= MAX_CUE_TIME_MS);
        assert!(!cue.text.contains("\n\n"), "a blank line inside a cue");
    }
}

// --- box and element trees built from random parts --------------------------------------------------------------------

const BOX_TYPES: [&[u8; 4]; 16] = [
    b"ftyp", b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"mvhd", b"tkhd", b"mdhd", b"hdlr", b"mvex",
    b"moof", b"traf", b"mdat", b"free",
];

/// A box with a right, wrong, zero or 64-bit size field around random bytes or child boxes.
fn mp4_tree() -> impl Strategy<Value = Vec<u8>> {
    let leaf = proptest::collection::vec(any::<u8>(), 0..40);
    let tree = leaf.prop_recursive(5, 64, 6, |inner| {
        proptest::collection::vec(inner, 0..4).prop_map(|c| c.concat())
    });
    proptest::collection::vec((0..BOX_TYPES.len(), 0u8..6, any::<u32>(), tree), 0..8).prop_map(|boxes| {
        let mut out = Vec::new();
        for (kind, mode, wrong, payload) in boxes {
            let right = (payload.len() + 8) as u32;
            let size = match mode {
                0..=2 => right,
                3 => wrong,
                4 => 0,
                _ => 1,
            };
            out.extend_from_slice(&size.to_be_bytes());
            out.extend_from_slice(BOX_TYPES[kind]);
            if mode == 5 {
                out.extend_from_slice(&(payload.len() as u64 + 16).to_be_bytes());
            }
            out.extend_from_slice(&payload);
        }
        out
    })
}

const IDS: [&[u8]; 12] = [
    &[0x1A, 0x45, 0xDF, 0xA3],
    &[0x18, 0x53, 0x80, 0x67],
    &[0x15, 0x49, 0xA9, 0x66],
    &[0x16, 0x54, 0xAE, 0x6B],
    &[0xAE],
    &[0xE0],
    &[0xE1],
    &[0x1F, 0x43, 0xB6, 0x75],
    &[0xA3],
    &[0xEC],
    &[0x42, 0x82],
    &[0x44, 0x89],
];

/// An element with a right, wrong, unknown or over-long size field around random bytes or child elements.
fn ebml_tree() -> impl Strategy<Value = Vec<u8>> {
    let leaf = proptest::collection::vec(any::<u8>(), 0..24);
    let tree = leaf.prop_recursive(5, 64, 6, |inner| {
        proptest::collection::vec(inner, 0..4).prop_map(|c| c.concat())
    });
    proptest::collection::vec((0..IDS.len(), 0u8..5, any::<u8>(), tree), 0..8).prop_map(|elements| {
        let mut out = Vec::new();
        for (kind, mode, wrong, payload) in elements {
            out.extend_from_slice(IDS[kind]);
            match mode {
                0..=2 if payload.len() < 127 => out.push(0x80 | payload.len() as u8),
                0..=2 => out.extend_from_slice(&[0x40 | (payload.len() >> 8) as u8, payload.len() as u8]),
                3 => out.push(wrong),
                _ => out.push(0xFF),
            }
            out.extend_from_slice(&payload);
        }
        out
    })
}

/// Pieces of the three subtitle formats that random input is built from.
const TOKENS: [&str; 24] = [
    "-->",
    "\n",
    "\r\n",
    "\n\n",
    ":",
    ",",
    ".",
    " ",
    "00",
    "01",
    "999",
    "WEBVTT",
    "NOTE",
    "1",
    "{\\i1}",
    "{\\b0}",
    "{\\r",
    "}",
    "\\N",
    "[Events]",
    "Dialogue: 0,0:00:01.00,0:00:02.00,A,,0,0,0,,",
    "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
    "text",
    "é",
];

proptest! {
    #![proptest_config(config())]

    #[test]
    fn mp4_readers_random_bytes_never_panic_or_hang(data in bytes()) {
        assert_boxes_sane(&data);
    }

    #[test]
    fn mp4_readers_mutated_fixtures_never_panic_or_hang(
        data in prop_oneof![mutated("h264_aac.mp4"), mutated("h264_aac_fmp4.mp4")],
    ) {
        assert_boxes_sane(&data);
    }

    #[test]
    fn mp4_readers_random_box_trees_never_panic_or_hang(data in mp4_tree()) {
        assert_boxes_sane(&data);
    }

    #[test]
    fn ebml_readers_random_bytes_never_panic_or_hang(data in bytes()) {
        assert_elements_sane(&data);
    }

    #[test]
    fn ebml_readers_mutated_fixtures_never_panic_or_hang(
        data in prop_oneof![mutated("h264_aac.mkv"), mutated("vp9_opus.webm")],
    ) {
        assert_elements_sane(&data);
    }

    #[test]
    fn ebml_readers_random_element_trees_never_panic_or_hang(data in ebml_tree()) {
        assert_elements_sane(&data);
    }

    #[test]
    fn ebml_vint_decoding_never_panics(data in proptest::collection::vec(any::<u8>(), 0..16), max in 1usize..9) {
        if let Ok(v) = ebml::decode_vint(&data, 0, max) {
            prop_assert!(usize::from(v.length) <= max && usize::from(v.length) <= data.len());
            prop_assert!(v.value < (1u64 << 56));
        }
    }

    #[test]
    fn subtitle_readers_random_bytes_never_panic_or_hang(data in bytes()) {
        for parsed in [
            timed("srt", || parse_srt(&data)),
            timed("webvtt", || parse_webvtt(&data)),
        ].into_iter().flatten() {
            assert_cues_sane(&parsed);
        }
        if let Ok(file) = timed("ass", || parse_ass(&data)) {
            drop(ass_to_cues(&file));
        }
    }

    #[test]
    fn subtitle_readers_random_lines_of_format_tokens_never_panic_or_hang(
        picks in proptest::collection::vec(0..TOKENS.len(), 0..80),
    ) {
        let parts: Vec<&str> = picks.iter().map(|&i| TOKENS[i]).collect();
        let text = parts.concat();
        for parsed in [parse_srt(text.as_bytes()), parse_webvtt(format!("WEBVTT\n\n{text}").as_bytes())].into_iter().flatten() {
            assert_cues_sane(&parsed);
        }
        let script = format!("[Events]\n{text}");
        if let Ok(file) = parse_ass(script.as_bytes()) {
            prop_assert!(file.events.iter().all(|e| e.start_ms <= e.end_ms));
            drop(ass_to_cues(&file));
        }
    }

    #[test]
    fn ass_override_conversion_balances_tags_and_never_panics(text in "\\PC{0,200}|[{}\\\\a-zA-Z0-9 ]{0,200}") {
        let out = timed("webvtt_text", || webvtt_text(&text, &[], "Default"));
        for tag in ["b", "i", "u"] {
            let opens = out.matches(&format!("<{tag}>")).count();
            let closes = out.matches(&format!("</{tag}>")).count();
            // Tags are closed at the end of the event; only the 64-entry stack of the reference limits it.
            prop_assert!(opens <= closes + 64, "{tag}: {opens} opened, {closes} closed in {out:?}");
        }
    }

    #[test]
    fn mutated_subtitle_fixtures_never_panic_or_hang(
        srt in mutated_text("subtitles/bom_crlf.srt"),
        vtt in mutated_text("subtitles/overlap.vtt"),
        ass in mutated_text("subtitles/rules.ass"),
    ) {
        if let Ok(p) = parse_srt(&srt) { assert_cues_sane(&p); }
        if let Ok(p) = parse_webvtt(&vtt) { assert_cues_sane(&p); }
        if let Ok(file) = parse_ass(&ass) { drop(ass_to_cues(&file)); }
    }
}

fn mutated_text(name: &'static str) -> impl Strategy<Value = Vec<u8>> {
    mutated(name)
}
