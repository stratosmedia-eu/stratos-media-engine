// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2014 Eejya Singh
// Copyright (c) Stratos Contributors. Modified: ported to Rust as a Spruce STL reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/stldec.c @ 1041abdc962f

//! Spruce STL subtitles: what `get_pts` and `stl_read_header` make of a file. A line is one cue:
//! `hh:mm:ss:ff , hh:mm:ss:ff , text`, the frame field `ff` read as hundredths of a second (the reference's time base is 1/100
//! and the frame digits are added as they are). Fields are one or two digits; the separators may have blanks around them.
//! `|` in the text is a line break in the reference's decoder; here the text is kept as written.
//!
//! The cue ends at its own end time (`end - start` as written); a cue whose end is before its start takes the next cue's
//! start (the shared queue rule of `finish_timed`).

use super::probe::{self, AVPROBE_SCORE_MAX};
use super::{Lines, Subtitles, Timed, finish_timed, take_number, text_of};
use crate::malformed::Malformed;

/// A time field: one or two digits (the reference's `%2d`).
const MAX_FIELD_DIGITS: usize = 2;

/// Hundredths of a second per hour, minute and second.
const HUNDREDTHS_PER_SECOND: u64 = 100;

/// Blanks skipped at `at`; the index after them.
fn skip_blanks(line: &[u8], at: usize) -> usize {
    at + line
        .get(at..)
        .map_or(0, |rest| rest.iter().take_while(|&&b| b == b' ' || b == b'\t').count())
}

/// One `hh:mm:ss:ff` time at `at`: the value in hundredths of a second and the index after it.
fn time(line: &[u8], at: usize) -> Option<(u64, usize)> {
    let at = skip_blanks(line, at);
    let (hours, used) = take_number(line.get(at..)?, MAX_FIELD_DIGITS)?;
    let mut at = at + used;
    let mut fields = [0u64; 3];
    for field in &mut fields {
        if line.get(at) != Some(&b':') {
            return None;
        }
        let (value, used) = take_number(line.get(at + 1..)?, MAX_FIELD_DIGITS)?;
        *field = value;
        at += 1 + used;
    }
    // `minutes`, `seconds`, the frame: the first field read was the hours.
    let [minutes, seconds, frames] = fields;
    let total = hours
        .checked_mul(3600)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)?
        .checked_mul(HUNDREDTHS_PER_SECOND)?
        .checked_add(frames)?;
    Some((total, at))
}

/// The ` , ` separator at `at` (blanks, a comma, blanks); the index after it.
fn separator(line: &[u8], at: usize) -> Option<usize> {
    let at = skip_blanks(line, at);
    if line.get(at) != Some(&b',') {
        return None;
    }
    Some(skip_blanks(line, at + 1))
}

/// Reads an STL file.
///
/// Lines that are not cues are skipped with no warning, as the reference skips them.
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit or more cues than the limit.
pub fn parse_stl(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    let mut events: Vec<Timed> = Vec::new();
    for line in Lines::new(data)? {
        let line = line?;
        let bytes = line.bytes;
        let Some((start, at)) = time(bytes, 0) else {
            continue;
        };
        let Some(at) = separator(bytes, at) else {
            continue;
        };
        let Some((end, at)) = time(bytes, at) else {
            continue;
        };
        let Some(at) = separator(bytes, at) else {
            continue;
        };
        let text = bytes.get(at..).unwrap_or_default();
        // `|` is a line break (`stl_03_bars`: the reference's decoder writes it as `\\N`, a line break in SRT).
        let text = text_of(text, &mut lossy).replace('|', "\n");
        if events.len() >= super::MAX_SUBTITLE_CUES {
            return Err(Malformed::new(line.offset, "more cues than the limit"));
        }
        let (Some(start_ms), Some(end_ms)) = (start.checked_mul(10), end.checked_mul(10)) else {
            out.warn(line.number, "time beyond the limit; dropped");
            continue;
        };
        events.push(Timed {
            line: line.number,
            offset: line.offset,
            start: start_ms,
            end: Some(end_ms),
            text,
            keeps_empty_text: false,
        });
    }
    finish_timed(events, &mut out)?;
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok(out)
}

/// Scans `hh:mm:ss:ff` using C `sscanf` rules (`%*d` when `max_width` is `None`, or `%2d` when `Some(2)`).
fn scan_c_time(mut s: &[u8], max_width: Option<usize>) -> Option<&[u8]> {
    for i in 0..4 {
        if i > 0 {
            s = s.strip_prefix(b":")?;
        }
        let (_, rest) = probe::scan_c_int(s, max_width)?;
        s = rest;
    }
    Some(s)
}

/// Scans `hh:mm:ss:ff , hh:mm:ss:ff , ` under C `sscanf` rules, returning the tail after the second comma separator.
fn scan_c_span(s: &[u8], max_width: Option<usize>) -> Option<&[u8]> {
    let rest = scan_c_time(s, max_width)?;
    let rest = probe::skip_c_space(rest).strip_prefix(b",")?;
    let rest = scan_c_time(rest, max_width)?;
    let rest = probe::skip_c_space(rest).strip_prefix(b",")?;
    Some(probe::skip_c_space(rest))
}

/// `stl_probe` (`libavformat/stldec.c:38-53`): skips an optional UTF-8 BOM, blank/`$`/`//` header lines, then checks
/// `%*d:%*d:%*d:%*d , %*d:%*d:%*d:%*d , %c`. Returns `AVPROBE_SCORE_MAX` (`100`) or `0`.
pub fn probe_score(data: &[u8]) -> u8 {
    let mut ptr = probe::c_str(data);
    if ptr.starts_with(&[0xEF, 0xBB, 0xBF]) {
        ptr = ptr.get(3..).unwrap_or_default();
    }
    while matches!(ptr.first(), Some(b'\r' | b'\n' | b'$')) || ptr.starts_with(b"//") {
        let inc = probe::next_line_start(ptr);
        if inc == 0 {
            break;
        }
        ptr = ptr.get(inc..).unwrap_or_default();
    }
    let Some(tail) = scan_c_span(ptr, None) else {
        return 0;
    };
    if tail.is_empty() { 0 } else { AVPROBE_SCORE_MAX }
}

/// Whether `parse_stl` parses `line` as a cue line (`hh:mm:ss:ff , hh:mm:ss:ff , ...`).
pub(crate) fn matches_cue(line: &[u8]) -> bool {
    let Some((_, at)) = time(line, 0) else {
        return false;
    };
    let Some(at) = separator(line, at) else {
        return false;
    };
    let Some((_, at)) = time(line, at) else {
        return false;
    };
    separator(line, at).is_some()
}

/// Whether the reference's `get_pts` (`libavformat/stldec.c:55-71`) parses `line` as a cue line.
pub(crate) fn c_get_pts_matches(line: &[u8]) -> bool {
    scan_c_span(line, Some(2)).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(text: &str) -> Subtitles {
        parse_stl(text.as_bytes()).expect("a readable STL file")
    }

    #[test]
    fn stl_reads_the_two_times_and_the_text_after_the_second_separator() {
        let sub = cues(
            "00:00:01:00 , 00:00:03:50 , first line\n00:00:04:00,00:00:05:25,second\n00:00:06:00 , 00:00:07:00 , last\n",
        );
        let spans: Vec<(u64, u64, &str)> = sub
            .cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect();
        assert_eq!(
            spans,
            vec![(1000, 3500, "first line"), (4000, 5250, "second"), (6000, 7000, "last")]
        );
    }

    #[test]
    fn stl_frames_are_hundredths_and_a_non_cue_line_is_skipped() {
        let sub = cues("header line\n00:00:01:12 , 00:00:02:05 , x\n00:00:03:00 , 00:00:04:00 , y\n");
        assert_eq!(sub.cues[0].start_ms, 1120);
        assert_eq!(sub.cues[0].end_ms, 2050);
        assert_eq!(sub.cues.len(), 2);
    }

    #[test]
    fn stl_an_empty_text_is_no_cue_and_an_end_before_the_start_takes_the_next_start() {
        let sub =
            cues("00:00:05:00 , 00:00:02:00 , back\n00:00:06:00 , 00:00:07:00 , \n00:00:07:00 , 00:00:08:00 , next\n");
        let spans: Vec<(u64, u64, &str)> = sub
            .cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect();
        assert_eq!(spans, vec![(5000, 6000, "back"), (7000, 8000, "next")]);
    }

    #[test]
    fn stl_three_digit_fields_are_not_cues() {
        let sub =
            cues("000:00:01:00 , 00:00:02:00 , x\n00:00:01:00 , 00:00:02:00 , ok\n00:00:03:00 , 00:00:04:00 , z\n");
        assert_eq!(sub.cues[0].text, "ok");
        assert_eq!(sub.cues.len(), 2);
    }

    #[test]
    fn stl_truncated_and_huge_inputs_do_not_panic() {
        let full = "00:00:01:00 , 00:00:03:00 , first\n";
        for n in 0..full.len() {
            let _ = parse_stl(&full.as_bytes()[..n]);
        }
        let _ = parse_stl(b"99:99:99:99 , 99:99:99:99 , x\n00:00:01:00 , 00:00:02:00 , y\n");
    }

    #[test]
    fn stl_probe_matches_upstream_rules() {
        assert_eq!(probe_score(b"$FontName = Arial\n00:00:01:00 , 00:00:02:00 , hi\n"), 100);
        assert_eq!(probe_score(b"// comment\r00:00:01:00 , 00:00:02:00 , hi\r"), 100);
        assert_eq!(probe_score(b"\xEF\xBB\xBF\n00:00:01:00 , 00:00:02:00 , hi\n"), 100);
        assert_eq!(probe_score(b"header\n00:00:01:00 , 00:00:02:00 , hi\n"), 0);
        assert_eq!(probe_score(b"00:00:01:00 , 00:00:02:00 ,   "), 0);
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_stl(&data);
        }

        #[test]
        fn time_and_comma_soup_never_panics(text in "[0-9:, a-z\\n]{0,300}") {
            let _ = parse_stl(text.as_bytes());
        }
    }
}
