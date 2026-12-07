// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: ported to Rust as SubViewer 2 and SubViewer 1 readers, 2026-10-30.
// Derived from: ffmpeg/libavformat/subviewerdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/subviewer1dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/subviewerdec.c @ 1041abdc962f

//! SubViewer subtitles: what `subviewer_read_header` and `subviewer1_read_header` make of a file.
//!
//! **SubViewer 2** (`parse_subviewer`): a header of `[...]` lines (`[INFORMATION]`, `[SUBTITLE]`, `[COLF]`, ...), then timing
//! lines `H:M:S.F,H:M:S.F` (the fraction is 1 to 3 digits: tenths, hundredths or milliseconds, as FFmpeg reads it) and text
//! lines until the next timing line. Text lines are joined with a newline; `[br]` inside a line is a newline too (the
//! reference's text decoder turns both into a line break). A timing line with no text makes no cue.
//!
//! **SubViewer 1** (`parse_subviewer1`): `******** START SCRIPT ********`, an optional `[DELAY]` line followed by the delay in
//! seconds, then `[H:M:S]` and one text line. A blank line after a `[H:M:S]` line ends the previous cue at that time; a cue
//! without one ends where the next cue starts (as the reference's subtitle queue sets it).
//!
//! Deviations from the reference, both on hostile input: a timing line with a negative or overflowing time is dropped with a
//! warning (the reference writes the overflowed end); a SubViewer 1 cue with no end is dropped (the reference writes an
//! overflowed end time for the last cue). Limits follow `security.md`: lines and cues are bounded as in the other readers,
//! every loop advances through the input and no field is indexed or unwrapped.

use super::{Lines, MAX_CUE_LINES, MAX_SUBTITLE_CUES, Subtitles, Timed, finish_timed, millis, number, text_of};
use crate::malformed::Malformed;

/// Longest digit run read for one clock field (hours, minutes, seconds) or the `[DELAY]` value: 9 digits.
const MAX_CLOCK_DIGITS: usize = 9;

/// Reads the digits at the start of `bytes` (after spaces and tabs) and returns the value and the bytes used.
fn take_digits(bytes: &[u8], max_digits: usize) -> Option<(u64, usize)> {
    let skipped = bytes.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
    let rest = bytes.get(skipped..)?;
    let count = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if count == 0 || count > max_digits {
        return None;
    }
    Some((number(rest.get(..count)?, count, count)?, skipped + count))
}

/// The bytes after the leading spaces (0x20 only: the reference keeps leading tabs).
fn skip_spaces(bytes: &[u8]) -> &[u8] {
    let skipped = bytes.iter().take_while(|&&b| b == b' ').count();
    bytes.get(skipped..).unwrap_or_default()
}

/// Reads one byte `expected` at `at`; returns the index after it.
fn expect_at(bytes: &[u8], at: usize, expected: u8) -> Option<usize> {
    (bytes.get(at) == Some(&expected)).then_some(at + 1)
}

/// Reads `H:M:S.F` at the start of `bytes`: the time in milliseconds and the bytes used. The fraction is 1 to 3 digits,
/// read as tenths, hundredths or milliseconds by its digit count (`.5` is 500 ms, `.25` is 250 ms, `.125` is 125 ms).
fn clock(bytes: &[u8]) -> Option<(u64, usize)> {
    let (hours, used) = take_digits(bytes, MAX_CLOCK_DIGITS)?;
    let at = expect_at(bytes, used, b':')?;
    let (minutes, used) = take_digits(bytes.get(at..)?, MAX_CLOCK_DIGITS)?;
    let at = expect_at(bytes, at + used, b':')?;
    let (seconds, used) = take_digits(bytes.get(at..)?, MAX_CLOCK_DIGITS)?;
    let at = expect_at(bytes, at + used, b'.')?;
    // The fraction takes no spaces (FFmpeg's `%n` offsets would count them): 1 to 3 digits, then the next byte.
    let digits = bytes.get(at..)?.iter().take_while(|b| b.is_ascii_digit()).count();
    if !(1..=3).contains(&digits) {
        return None;
    }
    let fraction = number(bytes.get(at..at + digits)?, digits, digits)?;
    let milliseconds = match digits {
        1 => fraction.checked_mul(100)?,
        2 => fraction.checked_mul(10)?,
        _ => fraction,
    };
    Some((millis(hours, minutes, seconds, milliseconds)?, at + digits))
}

/// A SubViewer 2 timing line: the start and end in milliseconds. Text after the end time is ignored, as `sscanf` does.
fn timing(line: &[u8]) -> Option<(u64, u64)> {
    let (start, used) = clock(line)?;
    let at = expect_at(line, used, b',')?;
    let (end, _) = clock(line.get(at..)?)?;
    Some((start, end))
}

/// A SubViewer 2 event being read: its timing line, the raw end time, and the text lines.
struct Event2 {
    line: usize,
    offset: u64,
    start: u64,
    end: u64,
    text: Vec<String>,
}

/// Text of a SubViewer 2 cue: the first line's leading spaces are dropped (as the reference's decoder does), the lines are
/// joined with a newline, and `[br]` inside them becomes a newline.
fn join_text(lines: &[String]) -> String {
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let line = if index == 0 {
                line.trim_start_matches(' ')
            } else {
                line.as_str()
            };
            line.replace("[br]", "\n")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads a SubViewer 2 file.
///
/// A line starting with `[` (other than `[br]`) is a header or style line and holds no text. A text line before the first
/// timing line fails the file (the reference refuses it too). Invalid UTF-8 is replaced and reported once.
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit, more cues than the limit, more text lines in one
/// cue than [`MAX_CUE_LINES`], or text before the first timing line.
pub fn parse_subviewer(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    let mut events: Vec<Event2> = Vec::new();
    for line in Lines::new(data)? {
        let line = line?;
        if line.bytes.first() == Some(&b'[') && !line.bytes.starts_with(b"[br]") {
            continue;
        }
        if let Some((start, end)) = timing(line.bytes) {
            if events.len() >= MAX_SUBTITLE_CUES {
                return Err(Malformed::new(line.offset, "more cues than the limit"));
            }
            events.push(Event2 {
                line: line.number,
                offset: line.offset,
                start,
                end,
                text: Vec::new(),
            });
            continue;
        }
        if line.bytes.is_empty() {
            continue;
        }
        let Some(event) = events.last_mut() else {
            return Err(Malformed::new(
                line.offset,
                "subtitle text before the first timing line",
            ));
        };
        if event.text.len() >= MAX_CUE_LINES {
            return Err(Malformed::new(line.offset, "cue with more lines than the limit"));
        }
        event.text.push(text_of(line.bytes, &mut lossy));
    }
    let timed: Vec<Timed> = events
        .into_iter()
        .map(|event| Timed {
            line: event.line,
            offset: event.offset,
            start: event.start,
            end: Some(event.end),
            text: join_text(&event.text),
            keeps_empty_text: false,
        })
        .collect();
    finish_timed(timed, &mut out)?;
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok(out)
}

/// A SubViewer 1 event: its start, its end when a blank line or the next event gave one, and its text.
struct Event1 {
    line: usize,
    offset: u64,
    start: u64,
    end: Option<u64>,
    text: String,
}

/// Reads `[H:M:S` at the start of `line` (the closing `]` is not required, as `sscanf` does not require it) and returns the
/// seconds.
fn stamp(line: &[u8]) -> Option<u64> {
    let rest = line.strip_prefix(b"[")?;
    let (hours, used) = take_digits(rest, MAX_CLOCK_DIGITS)?;
    let at = expect_at(rest, used, b':')?;
    let (minutes, used) = take_digits(rest.get(at..)?, MAX_CLOCK_DIGITS)?;
    let at = expect_at(rest, at + used, b':')?;
    let (seconds, _) = take_digits(rest.get(at..)?, MAX_CLOCK_DIGITS)?;
    hours
        .checked_mul(3600)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)
}

/// Reads a signed integer at the start of `line` (spaces first), as `sscanf("%d")` does.
fn signed(line: &[u8]) -> Option<i64> {
    let skipped = line.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
    let rest = line.get(skipped..)?;
    let (negative, digits) = match rest.first() {
        Some(b'-') => (true, rest.get(1..)?),
        Some(b'+') => (false, rest.get(1..)?),
        _ => (false, rest),
    };
    let (value, _) = take_digits(digits, MAX_CLOCK_DIGITS)?;
    let value = i64::try_from(value).ok()?;
    Some(if negative { -value } else { value })
}

/// Reads a SubViewer 1 file.
///
/// `[DELAY]` takes the next line as the delay in seconds (added to every stamp; a line without a number keeps the previous
/// delay). A stamp whose following line is blank ends the previous cue at the stamp's time. A stamp with a text line starts a
/// cue. A cue with no end is given the next cue's start; the last one, with no end, is dropped with a warning.
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit or more cues than the limit.
pub fn parse_subviewer1(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    let mut events: Vec<Event1> = Vec::new();
    let mut delay: i64 = 0;
    let mut lines = Lines::new(data)?;
    while let Some(line) = lines.next() {
        let line = line?;
        if line.bytes.starts_with(b"[DELAY]") {
            // The next line is read as the delay; a line that is not a number keeps the previous delay.
            if let Some(value) = lines.next().transpose()? {
                if let Some(seconds) = signed(value.bytes) {
                    delay = seconds;
                }
            }
            continue;
        }
        let Some(seconds) = stamp(line.bytes) else {
            continue;
        };
        let start_seconds = i64::try_from(seconds).ok().and_then(|s| s.checked_add(delay));
        let Some(start_seconds) = start_seconds.filter(|&s| s >= 0) else {
            out.warn(line.number, "stamp before time zero after the delay; dropped");
            continue;
        };
        let Some(start) = u64::try_from(start_seconds).ok().and_then(|s| s.checked_mul(1000)) else {
            out.warn(line.number, "stamp beyond the limit; dropped");
            continue;
        };
        // A stamp at the end of the file closes the previous cue, as a blank line would (the reference does the same).
        let Some(next) = lines.next().transpose()? else {
            if let Some(previous) = events.last_mut() {
                previous.end = Some(start);
            }
            break;
        };
        if next.bytes.is_empty() {
            if let Some(previous) = events.last_mut() {
                previous.end = Some(start);
            }
            continue;
        }
        if events.len() >= MAX_SUBTITLE_CUES {
            return Err(Malformed::new(line.offset, "more cues than the limit"));
        }
        events.push(Event1 {
            line: next.number,
            offset: line.offset,
            start,
            end: None,
            text: text_of(skip_spaces(next.bytes), &mut lossy),
        });
    }
    let timed: Vec<Timed> = events
        .into_iter()
        .map(|event| Timed {
            line: event.line,
            offset: event.offset,
            start: event.start,
            end: event.end,
            text: event.text,
            keeps_empty_text: false,
        })
        .collect();
    finish_timed(timed, &mut out)?;
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v2(text: &str) -> Subtitles {
        parse_subviewer(text.as_bytes()).expect("a readable SubViewer 2 file")
    }

    fn v1(text: &str) -> Subtitles {
        parse_subviewer1(text.as_bytes()).expect("a readable SubViewer 1 file")
    }

    #[test]
    fn subviewer2_reads_timings_fractions_and_multi_line_text() {
        let sub = v2(
            "[INFORMATION]\n[TITLE]x\n[END INFORMATION]\n[SUBTITLE]\n00:00:01.00,00:00:03.50\nHello\nworld\n\n00:00:04.5,00:00:06.250\nSecond\n",
        );
        assert_eq!(sub.cues.len(), 2);
        assert_eq!((sub.cues[0].start_ms, sub.cues[0].end_ms), (1000, 3500));
        assert_eq!(sub.cues[0].text, "Hello\nworld");
        assert_eq!((sub.cues[1].start_ms, sub.cues[1].end_ms), (4500, 6250));
        assert_eq!(sub.cues[1].text, "Second");
    }

    #[test]
    fn subviewer2_br_is_a_line_break_and_style_lines_are_skipped() {
        let sub = v2("[COLF]&H00FFFF\n[FONT]Arial\n00:00:01.000,00:00:02.000\n[br]Hello[br]world\n[STYLE]x\n");
        assert_eq!(sub.cues.len(), 1);
        assert_eq!(sub.cues[0].text, "\nHello\nworld");
    }

    #[test]
    fn subviewer2_timing_without_text_makes_no_cue_and_text_before_timing_fails() {
        let sub = v2("00:00:01.0,00:00:02.0\n00:00:03.0,00:00:04.0\nText\n");
        assert_eq!(sub.cues.len(), 1);
        assert_eq!(sub.cues[0].start_ms, 3000);
        assert!(parse_subviewer(b"Text first\n00:00:01.0,00:00:02.0\n").is_err());
    }

    #[test]
    fn subviewer2_fraction_digits_are_tenths_hundredths_or_milliseconds() {
        let sub = v2("00:00:01.5,00:00:02.25\na\n\n00:00:03.125,00:00:04.1\nb\n");
        assert_eq!((sub.cues[0].start_ms, sub.cues[0].end_ms), (1500, 2250));
        assert_eq!((sub.cues[1].start_ms, sub.cues[1].end_ms), (3125, 4100));
        // four fraction digits is not a timing line: the line is text, and the file has no timing before it
        assert!(parse_subviewer(b"00:00:01.1234,00:00:02.0\n").is_err());
    }

    #[test]
    fn subviewer2_out_of_order_timings_are_sorted_by_start() {
        // `v2_16_out_of_order`: the reference's queue sorts the events by start time
        let sub = v2(
            "[SUBTITLE]\n00:00:05.00,00:00:06.00\nlater cue\n\n00:00:01.00,00:00:02.00\nearlier cue\n\n00:00:03.00,00:00:04.00\nmiddle cue\n",
        );
        let starts: Vec<(u64, &str)> = sub.cues.iter().map(|c| (c.start_ms, c.text.as_str())).collect();
        assert_eq!(
            starts,
            vec![(1000, "earlier cue"), (3000, "middle cue"), (5000, "later cue")]
        );
    }

    #[test]
    fn subviewer2_a_repeated_cue_is_dropped_once() {
        // `v2_17_duplicate_cue`: a cue equal to the one before it (same start, end and text) is dropped with a warning
        let sub = v2(
            "00:00:01.00,00:00:02.00\nrepeated\n\n00:00:01.00,00:00:02.00\nrepeated\n\n00:00:03.00,00:00:04.00\nafter\n",
        );
        assert_eq!(
            sub.cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            vec!["repeated", "after"]
        );
        assert_eq!(sub.warnings.len(), 1);
    }

    #[test]
    fn subviewer1_out_of_order_stamps_are_sorted_by_start() {
        // `v1_14_out_of_order`: the cues are written in start order by the reference's queue
        let sub = v1(
            "[00:00:04]\nlast stamp\n[00:00:06]\n\n[00:00:02]\nmiddle\n[00:00:03]\n\n[00:00:00]\nfirst\n[00:00:09]\n\n",
        );
        let starts: Vec<(u64, &str)> = sub.cues.iter().map(|c| (c.start_ms, c.text.as_str())).collect();
        assert_eq!(starts, vec![(0, "first"), (2000, "middle"), (4000, "last stamp")]);
    }

    #[test]
    fn subviewer2_end_before_start_takes_the_next_start_or_is_dropped() {
        // the reference's queue gives a negative duration the next cue's start (`v2_10_end_before_start`)
        let sub = v2("00:00:05.0,00:00:02.0\nlate\n\n00:00:06.0,00:00:07.0\nok\n");
        assert_eq!(sub.cues.len(), 2);
        assert_eq!((sub.cues[0].start_ms, sub.cues[0].end_ms), (5000, 6000));
        assert!(sub.warnings.is_empty());
        // no later cue: dropped with a warning
        let last = v2("00:00:05.0,00:00:02.0\nlast\n");
        assert!(last.cues.is_empty());
        assert_eq!(last.warnings.len(), 1);
    }

    #[test]
    fn leading_spaces_of_the_first_line_are_dropped_and_tabs_kept() {
        // `v2_13_leading_space`, `v2_14_second_line_spaces`, `v1_13_spaces`, `v1_12_tab`
        let sub =
            v2("00:00:01.0,00:00:02.0\n   v2 spaces\n\t tab start\n\n00:00:03.0,00:00:04.0\nfirst\n   second spaced\n");
        assert_eq!(sub.cues[0].text, "v2 spaces\n\t tab start");
        assert_eq!(sub.cues[1].text, "first\n   second spaced");
        let sub1 = v1("[00:00:01]\n    spaced\n[00:00:02]\n\n[00:00:03]\n\ttab text\n[00:00:04]\n");
        assert_eq!(sub1.cues[0].text, "spaced");
        assert_eq!(sub1.cues[1].text, "\ttab text");
    }

    #[test]
    fn subviewer1_a_stamp_at_the_end_closes_the_previous_cue() {
        // `v1_11_stamp_eof`: the reference gives "first" the end 2 s
        let sub = v1("[00:00:01]\nfirst\n[00:00:02]\n");
        assert_eq!(sub.cues.len(), 1);
        assert_eq!((sub.cues[0].start_ms, sub.cues[0].end_ms), (1000, 2000));
    }

    #[test]
    fn subviewer1_delay_blank_lines_and_the_next_start_give_the_ends() {
        let sub = v1(
            "******** START SCRIPT ********\n[DELAY]\n2\n[00:00:01]\nHello one\n[00:00:03]\n\n[00:00:04]\nSecond\n[00:00:06]\nThird\n[00:00:09]\nlast\n",
        );
        let spans: Vec<(u64, u64, &str)> = sub
            .cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect();
        assert_eq!(
            spans,
            vec![
                (3000, 5000, "Hello one"),
                (6000, 8000, "Second"),
                (8000, 11000, "Third"),
            ]
        );
        assert_eq!(sub.warnings.len(), 1, "the last cue has no end and is dropped");
    }

    #[test]
    fn subviewer1_a_negative_delay_and_a_stamp_before_zero_are_dropped() {
        let sub = v1("[DELAY]\n-5\n[00:00:02]\nearly\n[00:00:10]\nlater\n\n");
        assert_eq!(sub.cues.len(), 0);
        assert_eq!(sub.warnings.len(), 2);
    }

    #[test]
    fn empty_and_garbage_files_have_no_cues() {
        assert!(v2("").cues.is_empty());
        assert!(v1("").cues.is_empty());
        assert!(v1("nothing here\n\n\n").cues.is_empty());
    }

    #[test]
    fn a_line_over_the_limit_is_malformed() {
        let long = format!("00:00:01.0,00:00:02.0\n{}\n", "a".repeat(5000));
        assert!(parse_subviewer(long.as_bytes()).is_err());
    }

    #[test]
    fn truncated_inputs_do_not_panic() {
        let full = "00:00:01.00,00:00:03.50\nHello\n\n";
        for n in 0..full.len() {
            let _ = parse_subviewer(&full.as_bytes()[..n]);
        }
        let full1 = "[DELAY]\n1\n[00:00:01]\nHello\n";
        for n in 0..full1.len() {
            let _ = parse_subviewer1(&full1.as_bytes()[..n]);
        }
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_subviewer(&data);
            let _ = parse_subviewer1(&data);
        }

        #[test]
        fn timing_like_text_never_panics_and_stays_bounded(text in "[0-9:.,\\[\\] a-z\\n-]{0,400}") {
            let _ = parse_subviewer(text.as_bytes());
            let _ = parse_subviewer1(text.as_bytes());
        }
    }
}
