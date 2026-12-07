// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Text subtitles: SRT and WebVTT readers and writers ([`srt`], [`webvtt`]). Cue times are milliseconds. A file is hostile
//! input (security.md): a line above [`MAX_SUBTITLE_LINE_BYTES`], more than [`MAX_SUBTITLE_CUES`] cues or a file above the
//! probe memory limit is [`Malformed`]; a cue that cannot be read (bad time, end before start, time beyond
//! [`MAX_CUE_TIME_MS`]) is dropped with a [`Warning`] and the rest of the file is still read ("playable with errors",
//! `PROBE-05-06-malformed.md`). Nothing recurses and every loop advances through the input.

pub mod aqtitle;
pub mod ass;
pub mod bitmap;
pub mod charset;
pub mod extract;
mod html_colors;
pub mod jacosub;
pub mod lrc;
pub mod microdvd;
pub mod mpl2;
pub mod mpsub;
pub mod pjs;
mod probe;
pub mod realtext;
pub mod reencode;
pub mod sami;
pub mod scc;
pub mod srt;
pub mod stl;
pub mod subviewer;
pub mod to_srt;
pub mod vplayer;
pub mod webvtt;

use crate::limits::{MAX_PROBE_MEMORY_PER_FILE, MAX_SUBTITLE_CUES, MAX_SUBTITLE_LINE_BYTES};
use crate::malformed::Malformed;

/// Latest start or end time of a cue: 1,000 hours. Proposal (no source in the repository); a film is under 10 hours, the reference accepts
/// `100:00:00` (edge case `hours_100.srt`), and
/// the rest is margin that keeps every time far from overflow. The case `S04` (hours `99999`) is dropped by it.
pub const MAX_CUE_TIME_MS: u64 = 1000 * 3_600_000;

pub(crate) use crate::limits::{MAX_ASS_STYLES, MAX_CUE_LINES};

/// One subtitle cue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    /// Start time in milliseconds.
    pub start_ms: u64,
    /// End time in milliseconds, not before the start.
    pub end_ms: u64,
    /// The text as written, markup tags included; lines are joined with `\n`.
    pub text: String,
    /// WebVTT cue identifier line, if the cue has one. SRT index numbers are not kept.
    pub identifier: Option<String>,
    /// WebVTT cue settings (`align:start line:0`) as written, if any.
    pub settings: Option<String>,
    /// The ASS style name of the event the cue came from (`Default`, `Top`), `None` for SRT and WebVTT cues.
    pub style: Option<String>,
}

/// Something that was skipped while reading, with the (1-based) line it was found on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Warning {
    /// Line number in the file.
    pub line: usize,
    /// Short fixed text naming what was skipped.
    pub reason: &'static str,
}

/// A read subtitle file: the cues in file order and what had to be skipped.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subtitles {
    /// The cues, in file order (not sorted: overlaps are kept).
    pub cues: Vec<Cue>,
    /// Skipped input. Empty for a clean file.
    pub warnings: Vec<Warning>,
}

impl Subtitles {
    pub(crate) fn warn(&mut self, line: usize, reason: &'static str) {
        // A broken file could warn on every line: keep the first warnings, the count is bounded by the cue limit.
        if self.warnings.len() < MAX_SUBTITLE_CUES {
            self.warnings.push(Warning { line, reason });
        }
    }

    pub(crate) fn push(&mut self, cue: Cue, offset: u64) -> Result<(), Malformed> {
        if self.cues.len() >= MAX_SUBTITLE_CUES {
            return Err(Malformed::new(offset, "more cues than the limit"));
        }
        self.cues.push(cue);
        Ok(())
    }
}

/// A line of the input with its position.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Line<'a> {
    /// Byte offset of the first byte.
    pub offset: u64,
    /// 1-based line number.
    pub number: usize,
    /// The bytes without the line end.
    pub bytes: &'a [u8],
}

/// Splits input into lines at `\n`, `\r\n` and `\r`; every call advances, a line above the limit stops the iteration
/// with `Err`.
pub(crate) struct Lines<'a> {
    data: &'a [u8],
    position: usize,
    number: usize,
}

impl<'a> Lines<'a> {
    /// Checks the file size and skips a UTF-8 byte order mark.
    pub(crate) fn new(data: &'a [u8]) -> Result<Self, Malformed> {
        if data.len() as u64 > MAX_PROBE_MEMORY_PER_FILE {
            return Err(Malformed::new(0, "subtitle file larger than the limit"));
        }
        let position = if data.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
        Ok(Self {
            data,
            position,
            number: 0,
        })
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = Result<Line<'a>, Malformed>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.position >= self.data.len() {
            return None;
        }
        let start = self.position;
        let rest = self.data.get(start..)?;
        let end = rest
            .iter()
            .position(|&b| b == b'\n' || b == b'\r')
            .unwrap_or(rest.len());
        let mut next = start + end;
        if self.data.get(next) == Some(&b'\r') && self.data.get(next + 1) == Some(&b'\n') {
            next += 2;
        } else if next < self.data.len() {
            next += 1;
        }
        self.position = next;
        self.number += 1;
        if end > MAX_SUBTITLE_LINE_BYTES {
            // Stop for good: the caller returns the error and drops the iterator.
            self.position = self.data.len();
            return Some(Err(Malformed::new(start as u64, "subtitle line longer than the limit")));
        }
        Some(Ok(Line {
            offset: start as u64,
            number: self.number,
            bytes: rest.get(..end).unwrap_or_default(),
        }))
    }
}

/// Text of a line: invalid UTF-8 is replaced and reported through `lossy`.
pub(crate) fn text_of(bytes: &[u8], lossy: &mut bool) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => {
            *lossy = true;
            String::from_utf8_lossy(bytes).into_owned()
        }
    }
}

/// Parses `digits` (ASCII, at most `max_digits`, at least `min_digits`) as a number.
pub(crate) fn number(digits: &[u8], min_digits: usize, max_digits: usize) -> Option<u64> {
    if digits.len() < min_digits || digits.len() > max_digits || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    digits
        .iter()
        .try_fold(0u64, |acc, &d| acc.checked_mul(10)?.checked_add(u64::from(d - b'0')))
}

/// Joins hours, minutes, seconds and milliseconds into milliseconds with checked arithmetic.
pub(crate) fn millis(hours: u64, minutes: u64, seconds: u64, millis: u64) -> Option<u64> {
    hours
        .checked_mul(3_600_000)?
        .checked_add(minutes.checked_mul(60_000)?)?
        .checked_add(seconds.checked_mul(1000)?)?
        .checked_add(millis)
}

/// Splits `HH:MM:SS` style fields at colons; `None` for more than `max_parts` parts.
pub(crate) fn split_colons(time: &[u8], max_parts: usize) -> Option<Vec<&[u8]>> {
    let parts: Vec<&[u8]> = time.split(|&b| b == b':').collect();
    (parts.len() <= max_parts).then_some(parts)
}

/// Trims spaces and tabs at both ends.
pub(crate) fn trim(bytes: &[u8]) -> &[u8] {
    let is_space = |b: &u8| *b == b' ' || *b == b'\t';
    let start = bytes.iter().position(|b| !is_space(b)).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|b| !is_space(b)).map_or(start, |p| p + 1);
    bytes.get(start..end).unwrap_or_default()
}

/// Finds `-->` and returns the trimmed text before and after it.
pub(crate) fn split_arrow(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = line.windows(3).position(|w| w == b"-->")?;
    Some((trim(line.get(..at)?), trim(line.get(at + 3..)?)))
}

/// A timed text event of a line-based reader: its start in milliseconds, its end when the file gives one, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Timed {
    /// Line number of the event's text (for warnings).
    pub line: usize,
    /// Byte offset of the event's line.
    pub offset: u64,
    /// Start in milliseconds.
    pub start: u64,
    /// End in milliseconds, or `None` when the file gives no duration.
    pub end: Option<u64>,
    /// Text of the event.
    pub text: String,
    /// Whether an empty text is still a cue: the reference keeps an LRC line that has only its newline (its packet is not
    /// empty), but drops an empty PJS or VPlayer text (no packet).
    pub keeps_empty_text: bool,
}

/// Turns timed events into cues, as the reference's subtitle queue does (`ff_subtitles_queue_finalize`): the events are
/// sorted by start time (then by position in the file); an event with no end, or with an end before its start, takes the
/// start of the next event; then an event equal to the one before it (same start, end and text) is dropped. An event with no
/// usable end and no next event, or beyond [`MAX_CUE_TIME_MS`], is dropped with a warning; an empty text is no cue.
pub(crate) fn finish_timed(mut events: Vec<Timed>, out: &mut Subtitles) -> Result<(), Malformed> {
    events.sort_by_key(|e| (e.start, e.offset));
    let starts: Vec<u64> = events.iter().map(|e| e.start).collect();
    let mut kept: Vec<(Cue, u64)> = Vec::new();
    for (index, event) in events.into_iter().enumerate() {
        // An empty event makes no packet in the reference, so it is no cue (and no warning), unless its line had a newline.
        if event.text.is_empty() && !event.keeps_empty_text {
            continue;
        }
        let end = match event.end {
            Some(end) if end >= event.start => end,
            _ => match starts.get(index + 1) {
                Some(&next) if next >= event.start => next,
                _ => {
                    out.warn(event.line, "cue without a usable end time; dropped");
                    continue;
                }
            },
        };
        if end > MAX_CUE_TIME_MS || event.start > MAX_CUE_TIME_MS {
            out.warn(event.line, "cue time beyond the limit; dropped");
            continue;
        }
        let cue = Cue {
            start_ms: event.start,
            end_ms: end,
            text: event.text,
            identifier: None,
            settings: None,
            style: None,
        };
        if kept.last().is_some_and(|(last, _)| {
            last.start_ms == cue.start_ms && last.end_ms == cue.end_ms && last.text == cue.text
        }) {
            out.warn(event.line, "duplicated cue dropped");
            continue;
        }
        kept.push((cue, event.offset));
    }
    for (cue, offset) in kept {
        out.push(cue, offset)?;
    }
    Ok(())
}

/// Reads at most `max_digits` ASCII digits at the start of `bytes`: the value and the number of bytes used.
pub(crate) fn take_number(bytes: &[u8], max_digits: usize) -> Option<(u64, usize)> {
    let count = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if count == 0 || count > max_digits {
        return None;
    }
    Some((number(bytes.get(..count)?, count, count)?, count))
}

/// Text lines of a cue, joined; empty lines are removed (a blank line ends a cue in both formats).
pub(crate) fn join_lines(lines: &[String]) -> String {
    lines
        .iter()
        .filter(|l| !l.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(data: &[u8]) -> Vec<(u64, usize, Vec<u8>)> {
        Lines::new(data)
            .expect("fits")
            .map(|l| l.expect("short lines"))
            .map(|l| (l.offset, l.number, l.bytes.to_vec()))
            .collect()
    }

    #[test]
    fn lines_split_at_lf_crlf_and_cr_and_skip_the_bom() {
        let got = lines(b"\xEF\xBB\xBFa\r\nb\rc\n\nd");
        assert_eq!(
            got,
            [
                (3, 1, b"a".to_vec()),
                (6, 2, b"b".to_vec()),
                (8, 3, b"c".to_vec()),
                (10, 4, vec![]),
                (11, 5, b"d".to_vec())
            ]
        );
        assert!(lines(b"").is_empty());
        assert_eq!(lines(b"x\n").len(), 1);
    }

    #[test]
    fn lines_over_the_limit_stop_with_malformed_at_the_line_start() {
        let mut data = b"ok\n".to_vec();
        data.extend(std::iter::repeat_n(b'x', MAX_SUBTITLE_LINE_BYTES + 1));
        data.extend_from_slice(b"\nafter\n");
        let results: Vec<_> = Lines::new(&data).expect("fits").collect();
        assert_eq!(results.len(), 2);
        assert_eq!(results[1].as_ref().expect_err("too long").offset, 3);
        let exact = [vec![b'y'; MAX_SUBTITLE_LINE_BYTES], b"\n".to_vec()].concat();
        assert!(Lines::new(&exact).expect("fits").all(|l| l.is_ok()));
    }

    #[test]
    fn number_and_millis_use_checked_arithmetic() {
        assert_eq!(number(b"0042", 1, 6), Some(42));
        assert_eq!(number(b"", 1, 6), None);
        assert_eq!(number(b"1234567", 1, 6), None);
        assert_eq!(number(b"1x", 1, 6), None);
        assert_eq!(number(&[b'9'; 30], 1, 40), None); // overflows u64
        assert_eq!(millis(1, 2, 3, 4), Some(3_723_004));
        assert_eq!(millis(u64::MAX, 0, 0, 0), None);
    }

    #[test]
    fn trim_and_arrow() {
        assert_eq!(trim(b" \t a b \t"), b"a b");
        assert_eq!(trim(b"   "), b"");
        assert_eq!(split_arrow(b"0:01 --> 0:02 x"), Some((&b"0:01"[..], &b"0:02 x"[..])));
        assert_eq!(split_arrow(b"no arrow"), None);
    }
}
