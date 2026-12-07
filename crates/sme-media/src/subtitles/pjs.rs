// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: ported to Rust as a PJS reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/pjsdec.c @ 1041abdc962f

//! PJS (Phoenix Japanimation Society) subtitles: what `read_ts` and `pjs_read_header` make of a file. A line is
//! one cue: `start,end,"text"`, the times in tenths of a second (FFmpeg's time base). The text is between the first and the
//! second `"` of the line (or the end of the line when there is no second quote). A line whose end is before its start is
//! skipped, as the reference skips it; the duration is `end - start`.
//!
//! The text is read as plain text: leading spaces are dropped (as the reference's text decoder does).

use super::{Lines, MAX_SUBTITLE_CUES, Subtitles, Timed, finish_timed, take_number, text_of};
use crate::malformed::Malformed;

/// Digits read for one time value: 9, as the other readers allow.
const MAX_TIME_DIGITS: usize = 9;

/// Milliseconds per PJS tick (1/10 s).
const MS_PER_TICK: u64 = 100;

/// Reads `start,end` at the start of `line` and returns the two times in ticks.
fn timing(line: &[u8]) -> Option<(u64, u64)> {
    let (start, used) = take_number(line, MAX_TIME_DIGITS)?;
    let rest = line.get(used..)?.strip_prefix(b",")?;
    let (end, _) = take_number(rest, MAX_TIME_DIGITS)?;
    Some((start, end))
}

/// The text of a PJS line: from after the first `"` to the next `"` (or the end of the line).
fn quoted(line: &[u8]) -> &[u8] {
    let after_first = match line.iter().position(|&b| b == b'"') {
        Some(at) => line.get(at + 1..).unwrap_or_default(),
        None => return &[],
    };
    let end = after_first.iter().position(|&b| b == b'"').unwrap_or(after_first.len());
    after_first.get(..end).unwrap_or_default()
}

/// Reads a PJS file.
///
/// A line that does not start with two times and a comma is skipped with no warning, as the reference skips it.
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit or more cues than the limit.
pub fn parse_pjs(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    let mut events: Vec<Timed> = Vec::new();
    for line in Lines::new(data)? {
        let line = line?;
        let Some((start, end)) = timing(line.bytes) else {
            continue;
        };
        if end < start {
            // The reference skips a line whose duration is negative (`read_ts` returns no time).
            continue;
        }
        let (Some(start_ms), Some(end_ms)) = (start.checked_mul(MS_PER_TICK), end.checked_mul(MS_PER_TICK)) else {
            out.warn(line.number, "time beyond the limit; dropped");
            continue;
        };
        if events.len() >= MAX_SUBTITLE_CUES {
            return Err(Malformed::new(line.offset, "more cues than the limit"));
        }
        let raw = quoted(line.bytes);
        let raw = raw
            .iter()
            .position(|&b| b != b' ')
            .and_then(|at| raw.get(at..))
            .unwrap_or_default();
        events.push(Timed {
            line: line.number,
            offset: line.offset,
            start: start_ms,
            end: Some(end_ms),
            text: text_of(raw, &mut lossy),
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
        parse_pjs(text.as_bytes()).expect("a readable PJS file")
    }

    #[test]
    fn pjs_reads_start_end_and_the_quoted_text() {
        let sub = cues("10,30,\"first line\"\n40,50,\"second\"\n");
        assert_eq!(
            sub.cues
                .iter()
                .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(1000, 3000, "first line"), (4000, 5000, "second")]
        );
    }

    #[test]
    fn pjs_text_stops_at_the_next_quote_and_an_empty_text_is_no_cue() {
        // `pjs_02_no_quote`, `pjs_09_empty_text`: the reference makes no event for an empty text
        let sub = cues("10,20,\"a\"b\"c\"\n30,40,no quotes\n50,60,\"\"\n70,80,\"x\"\n");
        assert_eq!(
            sub.cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            vec!["a", "x"]
        );
    }

    #[test]
    fn pjs_negative_duration_and_a_line_without_times_are_skipped() {
        let sub = cues("50,20,\"back\"\nnot pjs\n60,70,\"ok\"\n");
        assert_eq!(sub.cues.len(), 1);
        assert_eq!(sub.cues[0].text, "ok");
        assert!(sub.warnings.is_empty());
    }

    #[test]
    fn pjs_leading_spaces_of_the_text_are_dropped() {
        let sub = cues("10,20,\"   spaced\"\n");
        assert_eq!(sub.cues[0].text, "spaced");
    }

    #[test]
    fn pjs_truncated_and_huge_times_do_not_panic() {
        let full = "10,30,\"first\"\n";
        for n in 0..full.len() {
            let _ = parse_pjs(&full.as_bytes()[..n]);
        }
        let _ = parse_pjs(b"999999999,9999999999,\"x\"\n1,2,\"y\"\n");
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_pjs(&data);
        }

        #[test]
        fn comma_quote_soup_never_panics(text in "[0-9,\"a-z \\n]{0,300}") {
            let _ = parse_pjs(text.as_bytes());
        }
    }
}
