// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2014 StarBrilliant <m13253@hotmail.com>
// Copyright (c) Stratos Contributors. Modified: ported to Rust as an LRC lyrics reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/lrcdec.c @ 1041abdc962f

//! LRC lyrics: what `lrc_read_header` makes of a file. A line `[key:value]` (the key starts with a lowercase letter,
//! after optional spaces and tabs) is a metadata tag, kept in [`Lrc::metadata`]; `[offset:N]` is the time offset in
//! microseconds, as the reference reads it, and is not a tag. Any other line is a lyric: one or more time stamps
//! `[mm:ss.xx]` (the seconds are 0 to 60, the minutes any number up to 9 digits, a leading `-` makes the stamp negative),
//! followed by the text (the spaces and tabs and the stamps are not part of the text). Each stamp makes one cue with that
//! text, so `[00:01.00][00:02.00]text` is two cues.
//!
//! The reader is line-based and uses the shared [`Lines`] reader and [`finish_timed`] queue rule: an event without an end
//! takes the next event's start; the last one ends where it starts (the reference gives it a duration of one microsecond).

use super::{Lines, MAX_SUBTITLE_CUES, Subtitles, Timed, finish_timed, take_number, text_of};
use crate::malformed::Malformed;

/// Digits read for the minutes and the seconds of a stamp: 9, as the other readers allow.
const MAX_STAMP_DIGITS: usize = 9;

/// A parsed LRC file: its lyric cues, and the metadata tags (`[key:value]` lines) in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lrc {
    /// The lyric cues.
    pub subtitles: Subtitles,
    /// The metadata tags, key and value as written (the reference keeps the key's case).
    pub metadata: Vec<(String, String)>,
}

/// Spaces and tabs at the start of `bytes`.
fn is_blank(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

/// `bytes` without its leading spaces and tabs.
fn skip_blanks(bytes: &[u8]) -> &[u8] {
    let skipped = bytes.iter().take_while(|&&b| is_blank(b)).count();
    bytes.get(skipped..).unwrap_or_default()
}

/// Whether the line is a metadata tag: `[` and a lowercase letter after the blanks (the reference's `find_header`).
fn is_header(bytes: &[u8]) -> bool {
    let rest = skip_blanks(bytes);
    rest.first() == Some(&b'[') && rest.get(1).is_some_and(u8::is_ascii_lowercase)
}

/// The length of the time stamps at the start of a line (the reference's `count_ts`): blanks, brackets, and the digits and
/// `:`, `.`, `-` inside brackets. The text of the line starts after it.
fn count_ts(bytes: &[u8]) -> usize {
    let mut offset = 0;
    let mut in_brackets = 0usize;
    loop {
        match bytes.get(offset) {
            Some(&b) if is_blank(b) => offset += 1,
            Some(b'[') => {
                offset += 1;
                in_brackets += 1;
            }
            Some(b']') if in_brackets > 0 => {
                offset += 1;
                in_brackets -= 1;
            }
            Some(&b) if in_brackets > 0 && (b == b':' || b == b'.' || b == b'-' || b.is_ascii_digit()) => offset += 1,
            _ => break,
        }
    }
    offset
}

/// Reads one `[mm:ss.xx]` stamp at the start of `bytes` (after blanks). Returns the time in microseconds (negative for a
/// `[-` stamp) and the number of bytes used, through the first `]` (or the end of the line). `None` when the bytes are not a
/// stamp: seconds outside 0 to 60, no minutes or no seconds.
fn read_ts(bytes: &[u8]) -> Option<(i64, usize)> {
    // The reference runs `sscanf` on the line from its first byte, so a stamp after a space is not one (`lrc_06_spaces`).
    let rest = bytes;
    if rest.first() != Some(&b'[') {
        return None;
    }
    // The prefix is `[`, `[[` or `[-`: a `-` makes the stamp negative.
    let (negative, mut at) = match rest.get(1) {
        Some(b'-') => (true, 2),
        Some(b'[') => (false, 2),
        _ => (false, 1),
    };
    let (minutes, used) = take_number(rest.get(at..)?, MAX_STAMP_DIGITS)?;
    at += used;
    if rest.get(at) != Some(&b':') {
        return None;
    }
    at += 1;
    // `%lf` skips blanks before the number; the seconds are digits with an optional fraction.
    at += rest.get(at..)?.iter().take_while(|&&b| is_blank(b)).count();
    let (whole, used) = take_number(rest.get(at..)?, MAX_STAMP_DIGITS)?;
    at += used;
    let mut seconds = f64::from(u32::try_from(whole).ok()?);
    if rest.get(at) == Some(&b'.') {
        let fraction_digits = rest.get(at + 1..)?.iter().take_while(|b| b.is_ascii_digit()).count();
        if fraction_digits > 0 {
            let (fraction, used) = take_number(rest.get(at + 1..)?, MAX_STAMP_DIGITS)?;
            seconds += f64::from(u32::try_from(fraction).ok()?) / 10f64.powi(i32::try_from(used).ok()?);
        }
    }
    if !(0.0..=60.0).contains(&seconds) {
        return None;
    }
    let total = (f64::from(u32::try_from(minutes).ok()?) * 60.0 + seconds) * 1e6;
    // At most 9 digits of minutes: below 6.1e16 microseconds, so the value fits an i64 exactly enough for the cast.
    if !(0.0..9.0e18).contains(&total) {
        return None;
    }
    let micros = total.round_ties_even() as i64;
    let micros = if negative { -micros } else { micros };
    // The reference's `read_ts` stops after the first `]` (or at the end of the line).
    let end = rest.iter().position(|&b| b == b']').map_or(bytes.len(), |p| p + 1);
    Some((micros, end))
}

/// The `%d` of a header value: blanks, an optional sign, digits. The value and the sign are read as `sscanf` reads them.
fn signed_value(bytes: &[u8]) -> Option<i64> {
    let rest = skip_blanks(bytes);
    let (negative, digits) = match rest.first() {
        Some(b'-') => (true, rest.get(1..)?),
        Some(b'+') => (false, rest.get(1..)?),
        _ => (false, rest),
    };
    let (value, _) = take_number(digits, 18)?;
    let value = i64::try_from(value).ok()?;
    Some(if negative { -value } else { value })
}

/// A stamped line read before the file's timestamps are shifted: its time in microseconds (may be negative), its text, and
/// whether the line ended with a newline.
struct Pending {
    line: usize,
    offset: u64,
    pts: i64,
    text: String,
    newline: bool,
}

/// Whether a newline follows the line that starts at `offset` and has `len` bytes (a `\r` before the `\n` is part of it).
fn newline_follows(data: &[u8], offset: u64, len: usize) -> bool {
    let end = usize::try_from(offset).ok().and_then(|o| o.checked_add(len));
    let Some(end) = end else {
        return false;
    };
    match data.get(end) {
        Some(b'\n') => true,
        Some(b'\r') => data.get(end + 1) == Some(&b'\n'),
        _ => false,
    }
}

/// Reads an LRC file.
///
/// Lines that are neither metadata nor stamped lyrics are skipped. A stamp whose time would be negative after the offset is
/// dropped with a warning. The cues follow the shared queue rule of [`finish_timed`].
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit, or more cues or tags than the limit.
pub fn parse_lrc(data: &[u8]) -> Result<Lrc, Malformed> {
    let mut subtitles = Subtitles::default();
    let mut lossy = false;
    let mut metadata: Vec<(String, String)> = Vec::new();
    let mut offset_micros: i64 = 0;
    let mut events: Vec<Pending> = Vec::new();
    for line in Lines::new(data)? {
        let line = line?;
        let bytes = line.bytes;
        if is_header(bytes) {
            // `[key:value]`: the key runs from after `[` to the first `:` or `]`, the value from after the `:`.
            let (Some(colon), Some(right)) = (
                bytes.iter().position(|&b| b == b':'),
                bytes.iter().position(|&b| b == b']'),
            ) else {
                continue;
            };
            let key = bytes.get(1..colon.min(right)).unwrap_or_default();
            let value_end = if right > colon { right } else { bytes.len() };
            let value = bytes.get(colon + 1..value_end).unwrap_or_default();
            let as_offset = key == b"offset" && signed_value(value).is_some();
            if as_offset {
                offset_micros = signed_value(value).unwrap_or(offset_micros);
            } else {
                if metadata.len() >= MAX_SUBTITLE_CUES {
                    return Err(Malformed::new(line.offset, "more metadata tags than the limit"));
                }
                metadata.push((text_of(key, &mut lossy), text_of(value, &mut lossy)));
            }
            continue;
        }
        let text_at = count_ts(bytes);
        let text = bytes.get(text_at..).unwrap_or_default();
        let mut stamp_at = 0;
        while let Some((micros, used)) = bytes.get(stamp_at..).and_then(read_ts) {
            stamp_at += used;
            let Some(pts) = micros.checked_sub(offset_micros) else {
                subtitles.warn(line.number, "stamp outside the range; dropped");
                continue;
            };
            if events.len() >= MAX_SUBTITLE_CUES {
                return Err(Malformed::new(line.offset, "more cues than the limit"));
            }
            let newline = newline_follows(data, line.offset, bytes.len());
            events.push(Pending {
                line: line.number,
                offset: line.offset,
                pts,
                text: text_of(text, &mut lossy),
                newline,
            });
        }
    }
    // The reference's timestamps start at the earliest one: a negative stamp moves the whole file forward by its size.
    events.sort_by_key(|e| (e.pts, e.offset));
    let shift = events.iter().map(|e| e.pts).min().unwrap_or(0).min(0).unsigned_abs();
    let timed: Vec<Timed> = events
        .into_iter()
        .map(|e| {
            let pts = u64::try_from(i128::from(e.pts) + i128::from(shift)).unwrap_or(0);
            Timed {
                line: e.line,
                offset: e.offset,
                // microseconds rounded to the nearest millisecond
                start: pts.saturating_add(500) / 1000,
                end: None,
                text: e.text,
                keeps_empty_text: e.newline,
            }
        })
        .collect();
    let mut events = timed;
    // The reference's last cue has a duration of one microsecond (its time base), so it is written with its start as its
    // end (`lrc_01_basic`); the events are in the queue's order here, so the last one is the last in time.
    if let Some(last) = events.last_mut() {
        last.end = Some(last.start);
    }
    finish_timed(events, &mut subtitles)?;
    if lossy {
        subtitles.warn(0, "invalid UTF-8 replaced");
    }
    Ok(Lrc { subtitles, metadata })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lrc(text: &str) -> Lrc {
        parse_lrc(text.as_bytes()).expect("a readable LRC file")
    }

    fn spans(sub: &Subtitles) -> Vec<(u64, u64, &str)> {
        sub.cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect()
    }

    #[test]
    fn lrc_stamps_give_cues_and_the_next_stamp_is_the_end() {
        let file = lrc("[00:01.00]first\n[00:03.50]second\n[00:05.25]third\n[00:07.10]last\n");
        assert_eq!(
            spans(&file.subtitles),
            vec![
                (1000, 3500, "first"),
                (3500, 5250, "second"),
                (5250, 7100, "third"),
                (7100, 7100, "last")
            ]
        );
    }

    #[test]
    fn lrc_several_stamps_on_one_line_are_several_cues() {
        let file = lrc("[00:01.00][00:04.00]chorus\n[00:06.00]end\n[00:08.00]x\n");
        assert_eq!(spans(&file.subtitles)[0], (1000, 4000, "chorus"));
        assert_eq!(spans(&file.subtitles)[1], (4000, 6000, "chorus"));
    }

    #[test]
    fn lrc_metadata_tags_are_kept_and_the_offset_moves_every_stamp() {
        let file = lrc("[ar:Artist]\n[ti:Title]\n[offset:500]\n[00:01.00]a\n[00:02.00]b\n[00:03.00]c\n");
        assert_eq!(
            file.metadata,
            vec![
                ("ar".to_owned(), "Artist".to_owned()),
                ("ti".to_owned(), "Title".to_owned())
            ]
        );
        // the offset is in microseconds, as the reference reads it: 500 us
        assert_eq!(spans(&file.subtitles)[0], (1000, 2000, "a"));
    }

    #[test]
    fn lrc_spaces_before_the_text_are_dropped_and_other_lines_are_skipped() {
        // `lrc_06_spaces`: a stamp after a space is not a stamp; the blanks after a stamp are not text
        let file = lrc("  [00:01.00]   lost\n[00:02.00]   spaced\nnot a lyric line\n[00:03.00]end\n[00:04.00]x\n");
        assert_eq!(
            spans(&file.subtitles),
            vec![(2000, 3000, "spaced"), (3000, 4000, "end"), (4000, 4000, "x")]
        );
    }

    #[test]
    fn lrc_bad_seconds_and_a_stamp_without_minutes_are_not_stamps() {
        let file = lrc("[00:61.00]too many seconds\n[:01.00]no minutes\n[00:01.00]ok\n[00:02.00]x\n");
        assert_eq!(spans(&file.subtitles), vec![(1000, 2000, "ok"), (2000, 2000, "x")]);
    }

    #[test]
    fn lrc_last_cue_ends_where_it_starts() {
        // `lrc_01_basic`: the reference's last cue has a one-microsecond duration, written as a zero-length cue
        let file = lrc("[00:01.00]only\n");
        assert_eq!(spans(&file.subtitles), vec![(1000, 1000, "only")]);
        assert!(file.subtitles.warnings.is_empty());
    }

    #[test]
    fn lrc_truncated_and_huge_inputs_do_not_panic() {
        let full = "[offset:-5]\n[ar:x]\n[00:01.00][00:02.5]text\n";
        for n in 0..full.len() {
            let _ = parse_lrc(&full.as_bytes()[..n]);
        }
        let _ = parse_lrc(b"[999999999:59.999999999]a\n[1:2]b\n[00:00.1]c\n");
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_lrc(&data);
        }

        #[test]
        fn stamp_soup_never_panics(text in "[\\[\\]0-9:.\\-a-z \\t\\n]{0,300}") {
            let _ = parse_lrc(text.as_bytes());
        }
    }
}
