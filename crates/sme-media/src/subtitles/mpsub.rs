// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: ported to Rust as an MPSub reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/mpsubdec.c @ 1041abdc962f

//! MPSub (MPlayer) subtitles: what `mpsub_read_header` makes of a file. A timing line is `start duration` (two numbers,
//! seconds with up to 7 decimals; the rest of the line is ignored) and its text is the lines after it up to a blank line. A
//! start is relative to the end of the previous cue. `FORMAT=N` (3 < N < 100) makes the times frames at N per second; the last
//! such line of the file counts. The file's earliest start, when it is negative, moves the whole timeline to 0, as the
//! reference's stream start time does.
//!
//! Two reference quirks are kept: a value `0.x` with no integer part is read as `-0.x` (the sign test is `intval > 0`), so a
//! duration like `0.5` is negative and the file is refused ([`Malformed`]); and a fraction is read to 7 digits, truncated.

use super::{Line, Lines, MAX_SUBTITLE_CUES, Subtitles, Timed, finish_timed, text_of};
use crate::malformed::Malformed;

/// Ticks per second in the reference's time base (`TSBASE`).
const TSBASE: i128 = 10_000_000;

/// Fractional digits kept, as the reference's `parse_line` (its width of 8 counts the `.`).
const FRACTION_WIDTH: usize = 8;

/// `FORMAT=` frame rates taken as frames are those strictly between these bounds (the reference's test).
const MIN_FPS_EXCLUSIVE: i64 = 3;
const MAX_FPS_EXCLUSIVE: i64 = 100;

/// Reads one `%lld` at the start of `bytes`, as `sscanf` does: blanks skipped, an optional sign, at least one digit. The value
/// saturates like `strtoll`. Returns the value and the number of bytes used (from the start of `bytes`).
fn scan_long(bytes: &[u8]) -> Option<(i64, usize)> {
    let mut at = bytes.iter().take_while(|b| b.is_ascii_whitespace()).count();
    let negative = match bytes.get(at) {
        Some(b'-') => {
            at += 1;
            true
        }
        Some(b'+') => {
            at += 1;
            false
        }
        _ => false,
    };
    let digits = bytes.get(at..)?.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let value = bytes.get(at..at + digits)?.iter().fold(0i64, |acc, &d| {
        acc.saturating_mul(10).saturating_add(i64::from(d - b'0'))
    });
    Some((if negative { value.saturating_neg() } else { value }, at + digits))
}

/// One time value of `parse_line`: an integer, and a fraction after a `.` when there is one. Returns the value in ticks and
/// the bytes used. A `.` without digits is left unused (the reference reads the integer only).
fn scan_stamp(bytes: &[u8]) -> Option<(i128, usize)> {
    let (whole, used) = scan_long(bytes)?;
    if i128::from(whole) > i128::from(i64::MAX) / TSBASE || i128::from(whole) < i128::from(i64::MIN) / TSBASE {
        return None;
    }
    let whole = i128::from(whole) * TSBASE;
    if bytes.get(used) != Some(&b'.') {
        return Some((whole, used));
    }
    let Some((fraction, length)) = bytes.get(used + 1..).and_then(scan_long) else {
        return Some((whole, used));
    };
    if fraction < 0 {
        return None;
    }
    // The width counts the `.` and the digits (and any blanks the reference's `%lld` skipped).
    let width = length + 1;
    let mut fraction = i128::from(fraction);
    if width < FRACTION_WIDTH {
        // Fewer than 8 places: the power is below 10^8 and the product fits.
        fraction *= 10i128.pow(u32::try_from(FRACTION_WIDTH - width).ok()?);
    } else {
        // A power beyond i128 divides any i64 fraction to 0 (a hostile file with a fraction of 39 digits or more).
        let divisor = u32::try_from(width - FRACTION_WIDTH)
            .ok()
            .and_then(|exp| 10i128.checked_pow(exp));
        fraction = divisor.map_or(0, |divisor| fraction / divisor);
    }
    // The reference adds the fraction for a positive integer and subtracts it otherwise, so `0.5` is `-0.5`.
    let value = if whole > 0 { whole + fraction } else { whole - fraction };
    Some((value, used + 1 + length))
}

/// The start and duration of a timing line: two values, the rest of the line ignored.
fn timing(line: &[u8]) -> Option<(i128, i128)> {
    let (start, used) = scan_stamp(line)?;
    let (duration, _) = scan_stamp(line.get(used..)?)?;
    Some((start, duration))
}

/// The frame rate of a `FORMAT=N` line when N is in range: the reference's `sscanf("FORMAT=%d")` test.
fn frame_rate(line: &[u8]) -> Option<i64> {
    let rest = line.strip_prefix(b"FORMAT=")?;
    let blanks = rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
    let (fps, _) = scan_long(rest.get(blanks..)?)?;
    (fps > MIN_FPS_EXCLUSIVE && fps < MAX_FPS_EXCLUSIVE).then_some(fps)
}

/// Lines read one at a time with one line of look-ahead, so a text block can end at a blank line.
struct Cursor<'a> {
    lines: Lines<'a>,
    head: Option<Line<'a>>,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Result<Self, Malformed> {
        let mut lines = Lines::new(data)?;
        let head = lines.next().transpose()?;
        Ok(Self { lines, head })
    }

    fn peek(&self) -> Option<Line<'a>> {
        self.head
    }

    fn next_line(&mut self) -> Result<Option<Line<'a>>, Malformed> {
        let line = self.head.take();
        if line.is_some() {
            self.head = self.lines.next().transpose()?;
        }
        Ok(line)
    }
}

/// The text of a cue: blank lines before it are skipped, then the lines up to the next blank line (or the end), joined with a
/// newline. Empty when there is no such line.
fn read_text(cursor: &mut Cursor<'_>) -> Result<Vec<u8>, Malformed> {
    while cursor.peek().is_some_and(|line| line.bytes.is_empty()) {
        cursor.next_line()?;
    }
    let mut text = Vec::new();
    while let Some(line) = cursor.peek() {
        if line.bytes.is_empty() {
            break;
        }
        if !text.is_empty() {
            text.push(b'\n');
        }
        text.extend_from_slice(line.bytes);
        cursor.next_line()?;
    }
    Ok(text)
}

/// A cue before the timeline is shifted: its start and duration in ticks of the file's time base.
struct Pending {
    line: usize,
    offset: u64,
    start: i128,
    duration: i128,
    text: String,
}

/// Reads an MPSub file.
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit, more cues than the limit, a negative duration
/// (the reference refuses the file), or a time that overflows the reference's 64-bit timestamps.
pub fn parse_mpsub(data: &[u8]) -> Result<Subtitles, Malformed> {
    parse_mpsub_checked(data).map(|(sub, _)| sub)
}

/// Reads an MPSub file and reports whether any negative-start timeline shift is an exact number of milliseconds (when
/// `false`, FFmpeg's `AV_TIME_BASE` microsecond offset rounding can differ by 1 ms from tick-level shifting).
pub(crate) fn parse_mpsub_checked(data: &[u8]) -> Result<(Subtitles, bool), Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    let mut frames_per_second: Option<i64> = None;
    let mut pending: Vec<Pending> = Vec::new();
    let mut current: i128 = 0;
    let mut cursor = Cursor::new(data)?;
    while let Some(line) = cursor.next_line()? {
        if let Some(fps) = frame_rate(line.bytes) {
            frames_per_second = Some(fps);
            continue;
        }
        let Some((start, duration)) = timing(line.bytes) else {
            continue;
        };
        let text = read_text(&mut cursor)?;
        if text.is_empty() {
            continue;
        }
        if duration < 0 {
            return Err(Malformed::new(line.offset, "negative duration"));
        }
        if pending.len() >= MAX_SUBTITLE_CUES {
            return Err(Malformed::new(line.offset, "more cues than the limit"));
        }
        let Some(start) = current.checked_add(start) else {
            return Err(Malformed::new(line.offset, "time beyond the limit"));
        };
        let Some(end) = start.checked_add(duration) else {
            return Err(Malformed::new(line.offset, "time beyond the limit"));
        };
        if !fits_timestamp(start) || !fits_timestamp(end) {
            return Err(Malformed::new(
                line.offset,
                "time beyond the reference's 64-bit timestamps",
            ));
        }
        pending.push(Pending {
            line: line.number,
            offset: line.offset,
            start,
            duration,
            text: text_of(&text, &mut lossy),
        });
        current = end;
    }
    // The reference shifts a negative earliest time to 0 (its stream start time), whatever the frame rate.
    let shift = pending.iter().map(|p| p.start).min().map_or(0, |min| (-min).max(0));
    let tick = frames_per_second.map_or(TSBASE, |fps| TSBASE * i128::from(fps));
    let shift_exact_ms = shift == 0 || (shift.checked_mul(1000).is_some_and(|scaled| scaled % tick == 0));
    // The reference rounds the start and the duration to the nearest millisecond (halves up) and adds them.
    // a value that overflows is beyond the limit, so finish_timed drops it with a warning
    let to_ms = |ticks: i128| {
        ticks
            .checked_mul(2000)
            .and_then(|doubled| u64::try_from((doubled + tick) / (2 * tick)).ok())
            .unwrap_or(u64::MAX)
    };
    let events = pending
        .into_iter()
        .map(|p| {
            let start = to_ms(p.start + shift);
            Timed {
                line: p.line,
                offset: p.offset,
                start,
                end: Some(start.saturating_add(to_ms(p.duration))),
                text: p.text,
                keeps_empty_text: false,
            }
        })
        .collect();
    finish_timed(events, &mut out)?;
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok((out, shift_exact_ms))
}

/// `mpsub_probe` (`libavformat/mpsubdec.c:37-55`): scans lines in the NUL-delimited window for a line starting with
/// `FORMAT=TIME` (`AVPROBE_SCORE_EXTENSION` = `50`) or `FORMAT=` (`AVPROBE_SCORE_EXTENSION / 3` = `16`).
pub fn probe_score(data: &[u8]) -> u8 {
    let mut s = super::probe::c_str(data);
    while !s.is_empty() {
        if s.starts_with(b"FORMAT=TIME") {
            return super::probe::AVPROBE_SCORE_EXTENSION;
        }
        if s.starts_with(b"FORMAT=") {
            return super::probe::AVPROBE_SCORE_EXTENSION / 3;
        }
        let inc = super::probe::next_line_start(s);
        if inc == 0 {
            break;
        }
        s = s.get(inc..).unwrap_or_default();
    }
    0
}

/// Whether a tick count fits the reference's signed 64-bit timestamps.
fn fits_timestamp(ticks: i128) -> bool {
    ticks >= i128::from(i64::MIN) && ticks <= i128::from(i64::MAX)
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_fraction_longer_than_i128_powers_does_not_panic() {
        // Found in review: a fraction of more than 38 digits overflowed `10i128.pow(..)`.
        let long = format!("FORMAT=TIME\n1.{} 2\ntext\n", "1".repeat(60));
        let _ = parse_mpsub(long.as_bytes());
    }
    use super::*;

    fn cues(text: &str) -> Subtitles {
        parse_mpsub(text.as_bytes()).expect("a readable MPSub file")
    }

    fn spans(sub: &Subtitles) -> Vec<(u64, u64, &str)> {
        sub.cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect()
    }

    #[test]
    fn mpsub_starts_are_relative_to_the_previous_end() {
        // `mps_01_basic`: the first cue is 10 s for 20 s, the next starts 5 s after its end (35 s).
        let sub = cues("FORMAT=TIME\n10 20\nfirst line\n\n5 10\nsecond\nline two\n\n3 5\nthird\n\n");
        assert_eq!(
            spans(&sub),
            vec![
                (10_000, 30_000, "first line"),
                (35_000, 45_000, "second\nline two"),
                (48_000, 53_000, "third")
            ]
        );
    }

    #[test]
    fn mpsub_frame_rate_scales_the_times() {
        // `mps_02_frames`: at 25 frames a second, 10 frames is 0.4 s
        let sub = cues("FORMAT=25\n10 20\nframes\n\n5 10\nmore\n\n");
        assert_eq!(spans(&sub), vec![(400, 1200, "frames"), (1400, 1800, "more")]);
    }

    #[test]
    fn mpsub_the_last_valid_frame_rate_counts_and_format_time_does_not_reset_it() {
        // `mps_12_last_format`: FORMAT=TIME is not a number, so the frame rate of 30 stays
        let sub = cues("FORMAT=30\n3 3\nx\n\nFORMAT=TIME\n1 1\ny\n\n");
        assert_eq!(spans(&sub), vec![(100, 200, "x"), (233, 266, "y")]);
    }

    #[test]
    fn mpsub_a_negative_earliest_start_moves_the_timeline_to_zero() {
        // `t9`: the earliest start is -6 s, so every cue moves by 6 s
        let sub = cues("5 1\na\n\n-7 1\nb\n\n-6 1\nc\n\n");
        assert_eq!(
            spans(&sub),
            vec![(0, 1000, "c"), (5000, 6000, "b"), (11000, 12000, "a")]
        );
    }

    #[test]
    fn mpsub_a_zero_integer_with_a_fraction_is_negative_as_the_reference_reads_it() {
        // `mps_04_zero_int`: `0.5` is read as -0.5, so the next cue is 2 s after that end
        let sub = cues("0.5 1\nzero int fraction\n\n2 1\nnext\n\n");
        assert_eq!(spans(&sub), vec![(0, 1000, "zero int fraction"), (3000, 4000, "next")]);
    }

    #[test]
    fn mpsub_a_negative_duration_refuses_the_file() {
        // `mps_06_negative_dur`: the reference cannot open it
        assert!(parse_mpsub(b"10 -3\nnegative duration\n\n").is_err());
        assert!(parse_mpsub(b"1 0.5\nhalf\n\n").is_err());
    }

    #[test]
    fn mpsub_crlf_and_lines_without_times_are_handled() {
        // `mps_08_crlf`, `mps_09_skipped_lines`
        let sub = cues("10 20\r\none\r\n\r\n30 5\r\ntwo\r\n");
        assert_eq!(spans(&sub), vec![(10_000, 30_000, "one"), (60_000, 65_000, "two")]);
        let sub = cues("not mps\n10 20\na\n\nx y\n30 5\nb\n\n");
        assert_eq!(spans(&sub), vec![(10_000, 30_000, "a"), (60_000, 65_000, "b")]);
    }

    #[test]
    fn mpsub_a_timing_without_text_makes_no_cue_and_moves_nothing() {
        // `mps_13`: the text after a timing line is the next non-blank lines, whatever they look like
        let sub = cues("10 20\n\n10 20\ndup\n\n");
        assert_eq!(spans(&sub), vec![(10_000, 30_000, "10 20\ndup")]);
    }

    #[test]
    fn mpsub_start_and_duration_round_to_the_nearest_millisecond_halves_up() {
        // `mps_19_floor`: 1000.5 ms starts at 1001; the end is the rounded start plus the rounded duration (1001 + 1000)
        let sub = cues("1.0005 1\nfloor\n\n");
        assert_eq!(spans(&sub), vec![(1001, 2001, "floor")]);
        // `rtime2`: 1.0015 for 1.0015 is 1002 to 2004
        let sub = cues("1.0015 1.0015\nA\n\n");
        assert_eq!(spans(&sub), vec![(1002, 2004, "A")]);
    }

    #[test]
    fn mpsub_a_very_long_fraction_does_not_overflow() {
        // the fuzzer's crash (`mpsub` fuzz target): a fraction of 50 digits made a divisor beyond i128
        let long = format!("2 1.{}\nx\n\n", "5".repeat(50));
        assert_eq!(spans(&cues(&long)), vec![(2_000, 3_000, "x")]);
    }

    #[test]
    fn mpsub_truncated_and_huge_inputs_do_not_panic() {
        let full = "FORMAT=25\n10 20\nframes\n\n";
        for n in 0..full.len() {
            let _ = parse_mpsub(&full.as_bytes()[..n]);
        }
        let _ = parse_mpsub(b"9999999999999999999 9999999999999999999\nx\n\n1 1\ny\n\n");
    }

    #[test]
    fn mpsub_probe_matches_upstream_rules() {
        assert_eq!(probe_score(b"FORMAT=TIME\n10 20\nhi\n\n"), 50);
        assert_eq!(probe_score(b"# comment\nFORMAT=TIME\n"), 50);
        assert_eq!(probe_score(b"FORMAT=25\n10 20\nhi\n\n"), 16);
        assert_eq!(probe_score(b"FORMAT=25\nFORMAT=TIME\n"), 16);
        assert_eq!(probe_score(b"\xEF\xBB\xBFFORMAT=TIME\n"), 0);
        assert_eq!(probe_score(b"10 20\nhi\n\n"), 0);
    }

    #[test]
    fn mpsub_checked_shift_detects_non_millisecond_frame_shifts() {
        let (_, exact) = parse_mpsub_checked(b"FORMAT=TIME\n5 1\na\n\n-7 1\nb\n\n").expect("parses");
        assert!(exact);
        let (_, exact_24) = parse_mpsub_checked(b"FORMAT=24\n24 24\na\n\n-12 12\nb\n\n").expect("parses");
        assert!(exact_24);
        let (_, non_ms) = parse_mpsub_checked(b"FORMAT=24\n10 1\na\n\n-15 1\nb\n\n").expect("parses");
        assert!(!non_ms);
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_mpsub(&data);
        }

        #[test]
        fn number_soup_never_panics(text in "[0-9.+\\-a-zA-Z \\n]{0,300}") {
            let _ = parse_mpsub(text.as_bytes());
        }
    }
}
