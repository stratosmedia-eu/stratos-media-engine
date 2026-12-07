// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: ported to Rust as an MPL2 reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/mpl2dec.c @ 1041abdc962f

//! MPL2 subtitles: what `read_ts` and `mpl2_read_header` make of a file, and the event text that
//! `mpl2_event_to_ass` (libavcodec/mpl2dec.c) makes of it. A line is one cue: `[start][end]text` or `[start][]text`, with the
//! times in tenths of a second (1/10 s, FFmpeg's time base) and the text after the second `]` (its first character included).
//! A line without that shape, or without any text after the brackets, is skipped.
//!
//! The cue text is the ASS event text the reference's `-c:s ass` decoder writes: a run of `/`, `\` or `_` at the start of
//! each `|`-separated part becomes `{\i1}`, `{\b1}` or `{\u1}`; `|` becomes `\N`, preceded by `{\r}` when that part had a
//! mark; one leading space of the event is dropped; carriage returns and line feeds are removed.
//!
//! An end before the start, or no end (`[start][]`), makes the cue end where the next one starts, as the reference's queue
//! does (`finish_timed`). The reader keeps no state beyond the current line, and every loop advances through the input.

use super::{Lines, MAX_SUBTITLE_CUES, Subtitles, Timed, finish_timed, take_number, text_of};
use crate::malformed::Malformed;

/// Digits read for one time value: 9, as the other readers allow.
const MAX_TIME_DIGITS: usize = 9;

/// Milliseconds per MPL2 tick (1/10 s).
const MS_PER_TICK: u64 = 100;

/// Reads `[start][end]` or `[start][]` at the start of `line` and returns the start and end in ticks (the end is `None`
/// for the empty form) and the byte offset where the text starts (the character after the second `]`).
fn timing(line: &[u8]) -> Option<(u64, Option<u64>, usize)> {
    let rest = line.strip_prefix(b"[")?;
    let (start, used) = take_number(rest, MAX_TIME_DIGITS)?;
    let after = rest.get(used..)?.strip_prefix(b"]")?.strip_prefix(b"[")?;
    let (end, text) = match after.strip_prefix(b"]") {
        Some(text) => (None, text),
        None => {
            let (end, used) = take_number(after, MAX_TIME_DIGITS)?;
            (Some(end), after.get(used..)?.strip_prefix(b"]")?)
        }
    };
    // The text needs at least one byte (the reader's `%c`).
    text.first()?;
    Some((start, end, line.len().checked_sub(text.len())?))
}

/// The ASS event text of an MPL2 line, as `mpl2_event_to_ass` builds it. Works on bytes, so every byte of the input is
/// visited once and the loop advances at each step; the output is UTF-8 text (invalid input is replaced and reported).
fn event_text(raw: &[u8], lossy: &mut bool) -> String {
    let mut bytes: &[u8] = raw.strip_prefix(b" ").unwrap_or(raw);
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    while !bytes.is_empty() {
        let mut got_style = false;
        while let Some((&first, rest)) = bytes.split_first() {
            let tag: &[u8] = match first {
                b'/' => b"{\\i1}",
                b'\\' => b"{\\b1}",
                b'_' => b"{\\u1}",
                _ => break,
            };
            out.extend_from_slice(tag);
            got_style = true;
            bytes = rest;
        }
        while let Some((&first, rest)) = bytes.split_first() {
            if first == b'|' {
                break;
            }
            if first != b'\r' && first != b'\n' {
                out.push(first);
            }
            bytes = rest;
        }
        if let Some(rest) = bytes.strip_prefix(b"|") {
            if got_style {
                out.extend_from_slice(b"{\\r}");
            }
            out.extend_from_slice(b"\\N");
            bytes = rest;
        }
    }
    text_of(&out, lossy)
}

/// Reads an MPL2 file.
///
/// Times are tenths of a second; the cue's start and end are in milliseconds. Lines without an MPL2 timing are skipped with
/// no warning, as the reference skips them.
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit or more cues than the limit.
pub fn parse_mpl2(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    let mut events: Vec<Timed> = Vec::new();
    for line in Lines::new(data)? {
        let line = line?;
        let Some((start, end, text_at)) = timing(line.bytes) else {
            continue;
        };
        let Some(raw) = line.bytes.get(text_at..) else {
            continue;
        };
        if events.len() >= MAX_SUBTITLE_CUES {
            return Err(Malformed::new(line.offset, "more cues than the limit"));
        }
        let start_ms = start.checked_mul(MS_PER_TICK);
        let end_ms = end.and_then(|e| e.checked_mul(MS_PER_TICK));
        let Some(start_ms) = start_ms else {
            out.warn(line.number, "time beyond the limit; dropped");
            continue;
        };
        events.push(Timed {
            line: line.number,
            offset: line.offset,
            start: start_ms,
            end: end_ms,
            text: event_text(raw, &mut lossy),
            keeps_empty_text: false,
        });
    }
    finish_timed(events, &mut out)?;
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(text: &str) -> Subtitles {
        parse_mpl2(text.as_bytes()).expect("a readable MPL2 file")
    }

    #[test]
    fn mpl2_reads_both_forms_and_tenths_of_a_second() {
        let sub = cues("[10][30]first line\n[40][]second line\n[50][60]third\n");
        assert_eq!(
            sub.cues
                .iter()
                .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (1000, 3000, "first line"),
                (4000, 5000, "second line"),
                (5000, 6000, "third")
            ]
        );
    }

    #[test]
    fn mpl2_bar_is_a_newline_tag_and_style_marks_are_ass_tags() {
        // `mpl2_03_styles` and the reference's `-c:s ass` text: `/` italic, `\` bold, `|` a line break after a mark's reset
        let sub = cues("[1][2]/italic|\\bold line|plain_\n");
        assert_eq!(sub.cues[0].text, "{\\i1}italic{\\r}\\N{\\b1}bold line{\\r}\\Nplain_");
    }

    #[test]
    fn mpl2_a_line_without_the_shape_is_skipped() {
        let sub = cues("not mpl2\n[1][]\n[x][2]text\n[3][4]ok\n");
        assert_eq!(sub.cues.len(), 1);
        assert_eq!(sub.cues[0].text, "ok");
    }

    #[test]
    fn mpl2_end_before_start_takes_the_next_start() {
        let sub = cues("[50][20]back\n[60][70]next\n");
        assert_eq!((sub.cues[0].start_ms, sub.cues[0].end_ms), (5000, 6000));
        assert_eq!(sub.cues.len(), 2);
    }

    #[test]
    fn mpl2_last_cue_without_an_end_is_dropped() {
        let sub = cues("[10][]alone\n");
        assert!(sub.cues.is_empty());
        assert_eq!(sub.warnings.len(), 1);
    }

    #[test]
    fn mpl2_truncated_and_huge_times_do_not_panic() {
        let full = "[10][30]first\n";
        for n in 0..full.len() {
            let _ = parse_mpl2(&full.as_bytes()[..n]);
        }
        let big = "[999999999999999999][1]x\n[1][999999999999999999]y\n";
        let sub = cues(big);
        assert!(sub.cues.len() <= 2);
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_mpl2(&data);
        }

        #[test]
        fn bracket_soup_never_panics(text in "[\\[\\]0-9a-z|/\\\\_ \\n]{0,300}") {
            let _ = parse_mpl2(text.as_bytes());
        }
    }
}
