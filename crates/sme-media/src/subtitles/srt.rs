// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! SubRip (`.srt`): blocks of an optional index line, a timing line `HH:MM:SS,mmm --> HH:MM:SS,mmm` (a `.` is accepted for
//! the comma; text after the end time, such as coordinates, is ignored) and text lines, ended by a blank line. Index
//! numbers are optional (case `S02`) and not kept. As FFmpeg reads it, the digits after the comma are the number of
//! milliseconds (`,5` is 5 ms).

use super::{
    Cue, Lines, MAX_CUE_LINES, MAX_CUE_TIME_MS, Subtitles, join_lines, millis, number, split_arrow, split_colons,
    text_of, trim,
};
use crate::malformed::Malformed;

/// Parses `H+:MM:SS,mmm`: hours 1 to 6 digits, minutes and seconds 1 to 2 digits (up to 99, as lenient readers are),
/// milliseconds 1 to 3 digits.
fn time(bytes: &[u8]) -> Option<u64> {
    let bytes = trim(bytes);
    let split = bytes.iter().rposition(|&b| b == b',' || b == b'.')?;
    let (clock, fraction) = bytes.split_at_checked(split)?;
    let parts = split_colons(clock, 3)?;
    let &[hours, minutes, seconds] = parts.as_slice() else {
        return None;
    };
    millis(
        number(hours, 1, 6)?,
        number(minutes, 1, 2)?,
        number(seconds, 1, 2)?,
        // `fraction` starts with the separator.
        number(fraction.get(1..)?, 1, 3)?,
    )
}

/// A timing line: `Some((start, end))` in milliseconds when both times read, `Some` with `None`s never; the outer `None`
/// means the line is not a timing line at all (no arrow).
fn timing(line: &[u8]) -> Option<(Option<u64>, Option<u64>)> {
    let (left, right) = split_arrow(line)?;
    let end_token = right.split(|&b| b == b' ' || b == b'\t').next().unwrap_or_default();
    Some((time(left), time(end_token)))
}

/// Reads an SRT file.
///
/// Fails with [`Malformed`] for a line above the limit, a file above the memory limit or more cues than the limit. A cue
/// with a time that does not read, an end before the start or a time beyond [`MAX_CUE_TIME_MS`] is dropped with a warning,
/// as is text that belongs to no cue. Invalid UTF-8 is replaced and reported once.
pub fn parse_srt(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    // The cue being read: its timing line number, offset, times, text lines.
    struct Open {
        line: usize,
        offset: u64,
        times: Option<(u64, u64)>,
        text: Vec<String>,
    }
    let mut open: Option<Open> = None;
    let mut index_line: Option<usize> = None;
    let mut warned_missing_index = false;

    fn finish(open: Open, out: &mut Subtitles) -> Result<(), Malformed> {
        match open.times {
            None => out.warn(open.line, "timing line did not read; cue dropped"),
            Some((start, end)) if end < start => out.warn(open.line, "cue ends before it starts; dropped"),
            Some((start, end)) if end > MAX_CUE_TIME_MS || start > MAX_CUE_TIME_MS => {
                out.warn(open.line, "cue time beyond the limit; dropped");
            }
            Some((start_ms, end_ms)) => out.push(
                Cue {
                    start_ms,
                    end_ms,
                    text: join_lines(&open.text),
                    identifier: None,
                    settings: None,
                    style: None,
                },
                open.offset,
            )?,
        }
        Ok(())
    }

    for line in Lines::new(data)? {
        let line = line?;
        let blank = trim(line.bytes).is_empty();
        if let Some(cue) = open.as_mut() {
            if blank {
                if let Some(cue) = open.take() {
                    finish(cue, &mut out)?;
                }
                continue;
            }
            // A new block without the blank line before it: the previous text line was its index.
            if timing(line.bytes).is_some() {
                let mut previous = open.take().ok_or(Malformed::new(line.offset, "cue state lost"))?;
                if previous
                    .text
                    .last()
                    .is_some_and(|l| number(trim(l.as_bytes()), 1, 9).is_some())
                {
                    previous.text.pop();
                    index_line = Some(line.number);
                }
                finish(previous, &mut out)?;
            } else {
                // Bounded per cue: a file without blank lines would otherwise keep every line as a String.
                if cue.text.len() >= MAX_CUE_LINES {
                    return Err(Malformed::new(line.offset, "cue with more lines than the limit"));
                }
                cue.text.push(text_of(line.bytes, &mut lossy));
                continue;
            }
        } else if blank {
            index_line = None;
            continue;
        }
        match timing(line.bytes) {
            Some((start, end)) => {
                // Case S02: a cue without an index number is read, with one warning for the file (the reference refuses
                // such a file; many players accept it).
                if index_line.is_none() && !warned_missing_index {
                    warned_missing_index = true;
                    out.warn(line.number, "cue without an index number");
                }
                open = Some(Open {
                    line: line.number,
                    offset: line.offset,
                    times: start.zip(end),
                    text: Vec::new(),
                });
                index_line = None;
            }
            None if number(trim(line.bytes), 1, 9).is_some() && index_line.is_none() => index_line = Some(line.number),
            None => out.warn(line.number, "text outside a cue; skipped"),
        }
    }
    if let Some(cue) = open.take() {
        finish(cue, &mut out)?;
    }
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok(out)
}

/// `HH:MM:SS,mmm`.
fn format_time(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// Converts SubRip cues to ASS dialogue text (`ff_htmlmarkup_to_ass`) and runs an encoder (`webvtt_text` or
/// `subrip_text`). Returns `None` if `convert` returns `None` or a cue holds NUL bytes.
fn srt_cues_with(cues: &[Cue], convert: impl Fn(&str) -> Option<String>) -> Option<Vec<Cue>> {
    let mut out = Vec::with_capacity(cues.len());
    for cue in cues {
        let ass_bytes = super::sami::html_to_ass_for_srt(cue.text.as_bytes()).ok()??;
        let ass = std::str::from_utf8(&ass_bytes).ok()?;
        let text = convert(ass.trim_start_matches(' '))?;
        out.push(Cue { text, ..cue.clone() });
    }
    Some(out)
}

/// Converts SubRip cues to WebVTT cues using FFmpeg's `ff_htmlmarkup_to_ass` and `webvttenc` rules.
pub fn srt_cues_to_webvtt(cues: &[Cue]) -> Vec<Cue> {
    srt_cues_with(cues, |ass| Some(super::ass::webvtt_text(ass, &[], "Default"))).unwrap_or_else(|| cues.to_vec())
}

/// Converts SubRip cues to SubRip encoder output (`ff_htmlmarkup_to_ass` -> `ff_ass_split_dialog` -> `srtenc.c`).
#[must_use]
pub fn srt_cues_to_srt(cues: &[Cue]) -> Option<Vec<Cue>> {
    srt_cues_with(cues, |ass| super::ass::subrip_text(ass, &[], ""))
}

/// Writes cues as SRT: index from 1, `HH:MM:SS,mmm` times, the text as given, a blank line after each cue (the layout
/// of the reference's SRT output). Empty text lines inside a cue are left out, they would end the cue.
pub fn write_srt(cues: &[Cue]) -> String {
    let mut out = String::new();
    for (i, cue) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n",
            i + 1,
            format_time(cue.start_ms),
            format_time(cue.end_ms)
        ));
        out.push_str(&join_lines(&cue.text.lines().map(str::to_owned).collect::<Vec<_>>()));
        out.push_str("\n\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(text: &str) -> Subtitles {
        parse_srt(text.as_bytes()).expect("not malformed")
    }

    #[test]
    fn parse_srt_reads_index_timing_and_multi_line_text() {
        let s = cues("1\n00:00:00,500 --> 00:00:01,500\nHello, SME\n\n2\n00:00:01,800 --> 00:00:02,800\nA\nB\n\n");
        assert!(s.warnings.is_empty());
        let got: Vec<_> = s.cues.iter().map(|c| (c.start_ms, c.end_ms, c.text.as_str())).collect();
        assert_eq!(got, [(500, 1500, "Hello, SME"), (1800, 2800, "A\nB")]);
    }

    #[test]
    fn parse_srt_without_index_numbers_and_with_dot_separator_and_crlf() {
        let s = cues(
            "00:00:01.000 --> 00:00:02.000\r\nNo index\r\n\r\n00:01:00,000 --> 00:01:01,000 X1:1 X2:2\r\nSecond\r\n",
        );
        // S02: read, with one warning for the file.
        assert_eq!(s.warnings.len(), 1);
        assert_eq!(
            (s.warnings[0].line, s.warnings[0].reason),
            (1, "cue without an index number")
        );
        assert_eq!(s.cues.len(), 2);
        assert_eq!((s.cues[1].start_ms, s.cues[1].end_ms), (60_000, 61_000));
    }

    #[test]
    fn parse_srt_milliseconds_are_the_digits_as_ffmpeg_reads_them() {
        let s = cues("00:00:01,5 --> 00:00:02,25\nx\n");
        assert_eq!((s.cues[0].start_ms, s.cues[0].end_ms), (1005, 2025));
    }

    #[test]
    fn parse_srt_missing_blank_line_between_cues_still_splits() {
        let s = cues("1\n00:00:00,000 --> 00:00:01,000\nOne\n2\n00:00:01,000 --> 00:00:02,000\nTwo\n");
        let texts: Vec<_> = s.cues.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["One", "Two"]);
    }

    #[test]
    fn parse_srt_bad_cues_are_dropped_with_a_warning_and_the_rest_is_read() {
        // S03 end before start, S04 hours 99999, a time that does not read, then a good cue.
        let s = cues(
            "1\n00:00:02,000 --> 00:00:01,000\nback\n\n2\n99999:00:00,000 --> 99999:00:01,000\nfar\n\n3\n00:xx:00,000 --> 00:00:01,000\nbad\n\n4\n00:00:03,000 --> 00:00:04,000\nok\n",
        );
        assert_eq!(s.cues.len(), 1);
        assert_eq!(s.cues[0].text, "ok");
        assert_eq!(s.warnings.iter().map(|w| w.line).collect::<Vec<_>>(), [2, 6, 10]);
    }

    #[test]
    fn parse_srt_invalid_utf8_is_replaced_with_one_warning() {
        let mut data = b"1\n00:00:00,000 --> 00:00:01,000\nbad ".to_vec();
        data.extend_from_slice(&[0xFF, 0xFE, 0xC3, 0x28]);
        data.extend_from_slice(b"\n");
        let s = parse_srt(&data).expect("not malformed");
        assert_eq!(s.cues.len(), 1);
        assert!(s.cues[0].text.contains('\u{FFFD}'));
        assert_eq!(s.warnings.len(), 1);
    }

    #[test]
    fn parse_srt_a_line_over_the_limit_is_malformed() {
        let mut data = b"1\n00:00:00,000 --> 00:00:01,000\n".to_vec();
        data.extend(std::iter::repeat_n(b'x', 1_048_576));
        let m = parse_srt(&data).expect_err("S05");
        assert_eq!(m.offset, 32);
    }

    #[test]
    fn parse_srt_empty_and_garbage_files_have_no_cues() {
        assert!(cues("").cues.is_empty());
        let s = cues("hello\nworld\n");
        assert!(s.cues.is_empty());
        assert_eq!(s.warnings.len(), 2);
    }

    #[test]
    fn srt_cues_to_webvtt_keeps_i_b_u_drops_s_and_font_and_closes_open_tags() {
        let one = |text: &str| {
            let cue = Cue {
                start_ms: 0,
                end_ms: 1,
                text: text.to_owned(),
                identifier: None,
                settings: None,
                style: None,
            };
            srt_cues_to_webvtt(&[cue])[0].text.clone()
        };
        assert_eq!(one("<i>a</i> <B>b</B> <u>c</u>"), "<i>a</i> <b>b</b> <u>c</u>");
        assert_eq!(one("<s>d</s> <font color=\"#ff0000\">e</font> f"), "d e f");
        assert_eq!(one("x<br>y\nz"), "x\ny\nz");
        assert_eq!(one("{\\an8}top & <3 &amp; \"q\""), "top & <3 &amp; \"q\"");
        assert_eq!(one("<i>open\nclosed"), "<i>open\nclosed</i>");
        // The reference reads `< b >` as a bold tag, and `<3` is text.
        assert_eq!(one("a < b > c <"), "a <b> c <</b>");
        assert_eq!(one("<3 and 2<5"), "<3 and 2<5");
    }

    #[test]
    fn srt_cues_to_srt_keeps_fonts_colors_strikethrough_and_alignments() {
        let one = |text: &str| {
            let cue = Cue {
                start_ms: 0,
                end_ms: 1,
                text: text.to_owned(),
                identifier: None,
                settings: None,
                style: None,
            };
            srt_cues_to_srt(&[cue]).unwrap()[0].text.clone()
        };
        assert_eq!(
            one("<i>a</i> <B>b</B> <s>c</s> <u>d</u>"),
            "<i>a</i> <b>b</b> <s>c</s> <u>d</u>"
        );
        assert_eq!(
            one("<font color=\"#ff0000\" size=\"20\" face=\"Arial\">red</font>"),
            "<font color=\"#ff0000\"><font size=\"20\"><font face=\"Arial\">red</font></font></font>"
        );
        assert_eq!(one("{\\an8}top {\\an5}ignored"), "{\\an8}top ignored");
        assert_eq!(one("  leading and\r\ntrail  "), "leading and\ntrail");
        let bad = Cue {
            start_ms: 0,
            end_ms: 1,
            text: "<font color=\"bikeshed\">x</font>".to_owned(),
            identifier: None,
            settings: None,
            style: None,
        };
        assert!(srt_cues_to_srt(&[bad]).is_none());
    }

    #[test]
    fn write_srt_round_trips_and_formats_times() {
        let s = cues("1\n01:02:03,004 --> 01:02:04,000\nA\nB\n\n");
        let text = write_srt(&s.cues);
        assert_eq!(text, "1\n01:02:03,004 --> 01:02:04,000\nA\nB\n\n");
        assert_eq!(parse_srt(text.as_bytes()).expect("valid").cues, s.cues);
    }
}
