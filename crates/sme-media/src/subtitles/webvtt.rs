// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: WebVTT cue text to ASS ported to Rust (SUB-01a), 2026-11-15.
// Derived from: ffmpeg/libavcodec/webvttdec.c @ 1041abdc962f

//! WebVTT (`.vtt`, W3C WebVTT): the `WEBVTT` signature line, a header block, then blocks separated by blank lines: `NOTE`,
//! `STYLE` and `REGION` blocks (skipped) and cues with an optional identifier line, a timing line
//! `[HH:]MM:SS.mmm --> [HH:]MM:SS.mmm [settings]` and text. The signature is required (case `V01`).

use super::{
    Cue, Line, Lines, MAX_CUE_LINES, MAX_CUE_TIME_MS, Subtitles, join_lines, millis, number, split_arrow, split_colons,
    text_of, trim,
};
use crate::malformed::Malformed;

/// Parses a WebVTT timestamp: hours optional (2 or more digits), minutes and seconds 2 digits (up to 59), milliseconds
/// exactly 3 digits.
fn time(bytes: &[u8]) -> Option<u64> {
    let dot = bytes.iter().rposition(|&b| b == b'.')?;
    let (clock, fraction) = bytes.split_at_checked(dot)?;
    let parts = split_colons(clock, 3)?;
    let (hours, minutes, seconds) = match *parts.as_slice() {
        [m, s] => (0, number(m, 2, 2)?, number(s, 2, 2)?),
        [h, m, s] => (number(h, 2, 6)?, number(m, 2, 2)?, number(s, 2, 2)?),
        _ => return None,
    };
    if minutes > 59 || seconds > 59 {
        return None;
    }
    // `fraction` starts with the dot.
    millis(hours, minutes, seconds, number(fraction.get(1..)?, 3, 3)?)
}

/// The signature line: `WEBVTT` alone or followed by a space or tab and anything.
fn is_signature(line: &[u8]) -> bool {
    line.strip_prefix(b"WEBVTT")
        .is_some_and(|rest| rest.first().is_none_or(|&b| b == b' ' || b == b'\t'))
}

/// True when a block's first line starts a block kind that is not a cue.
fn is_other_block(line: &[u8]) -> bool {
    [&b"NOTE"[..], b"STYLE", b"REGION"].iter().any(|kind| {
        line.strip_prefix(*kind)
            .is_some_and(|rest| rest.first().is_none_or(|&b| b == b' ' || b == b'\t'))
    })
}

/// Reads a WebVTT file.
///
/// Fails with [`Malformed`] when the first line is not the `WEBVTT` signature, for a line above the limit, a file above the
/// memory limit or more cues than the limit. A cue whose times do not read, whose end is before its start or beyond
/// [`MAX_CUE_TIME_MS`] is dropped with a warning (case `V02`), as is a block without a timing line.
pub fn parse_webvtt(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut lines = Lines::new(data)?;
    match lines.next() {
        Some(first) if is_signature(first?.bytes) => {}
        _ => return Err(Malformed::new(0, "WebVTT signature missing")),
    }
    let mut out = Subtitles::default();
    let mut lossy = false;
    // The header runs to the first blank line; then blocks of consecutive non-blank lines, separated by blank lines.
    // Each block becomes a cue as soon as it ends, so only one block's lines are held (holding every line
    // of the file cost about 32 bytes per input line, 1 GB for a 64 MB file of short lines).
    let mut in_header = true;
    let mut block: Vec<Line> = Vec::new();
    for line in lines {
        let line = line?;
        if trim(line.bytes).is_empty() {
            in_header = false;
            if !block.is_empty() {
                read_block(&block, &mut out, &mut lossy)?;
                block.clear();
            }
        } else if !in_header {
            if block.len() >= MAX_CUE_LINES {
                return Err(Malformed::new(line.offset, "cue with more lines than the limit"));
            }
            block.push(line);
        }
    }
    if !block.is_empty() {
        read_block(&block, &mut out, &mut lossy)?;
    }
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok(out)
}

/// Turns one block into a cue (or skips it with a warning, as the reference does).
fn read_block(block: &[Line], out: &mut Subtitles, lossy: &mut bool) -> Result<(), Malformed> {
    let Some(&first) = block.first() else {
        return Ok(());
    };
    if is_other_block(first.bytes) {
        return Ok(());
    }
    let timing_at = if split_arrow(first.bytes).is_some() {
        0
    } else if block.get(1).is_some_and(|l| split_arrow(l.bytes).is_some()) {
        1
    } else {
        out.warn(first.number, "block without a timing line; skipped");
        return Ok(());
    };
    let Some(&timing_line) = block.get(timing_at) else {
        return Ok(());
    };
    let Some((left, right)) = split_arrow(timing_line.bytes) else {
        return Ok(());
    };
    let (end_token, settings) = match right.iter().position(|&b| b == b' ' || b == b'\t') {
        Some(at) => {
            let (end_token, settings) = right.split_at(at.min(right.len()));
            (end_token, trim(settings))
        }
        None => (right, &b""[..]),
    };
    let (Some(start_ms), Some(end_ms)) = (time(left), time(end_token)) else {
        out.warn(timing_line.number, "timing line did not read; cue dropped");
        return Ok(());
    };
    if end_ms < start_ms {
        out.warn(timing_line.number, "cue ends before it starts; dropped");
        return Ok(());
    }
    if start_ms > MAX_CUE_TIME_MS || end_ms > MAX_CUE_TIME_MS {
        out.warn(timing_line.number, "cue time beyond the limit; dropped");
        return Ok(());
    }
    let text: Vec<String> = block
        .get(timing_at + 1..)
        .unwrap_or_default()
        .iter()
        .map(|l| text_of(l.bytes, lossy))
        .collect();
    let identifier = (timing_at == 1).then(|| text_of(first.bytes, lossy));
    out.push(
        Cue {
            start_ms,
            end_ms,
            text: join_lines(&text),
            identifier,
            settings: (!settings.is_empty()).then(|| text_of(settings, lossy)),
            style: None,
        },
        timing_line.offset,
    )?;
    Ok(())
}

/// `MM:SS.mmm`, or `HH:MM:SS.mmm` from one hour on: the short form the reference writes.
fn format_time(ms: u64) -> String {
    let (hours, minutes, seconds, millis) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if hours == 0 {
        format!("{minutes:02}:{seconds:02}.{millis:03}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
    }
}

/// Writes cues as WebVTT in the layout of the reference's output: `WEBVTT`, then per cue a blank line, the timing line
/// (with identifier before and settings after when the cue has them) and the text. The text is passed through as WebVTT
/// markup; blank lines inside it are left out and `-->` is written as `--&gt;` (neither may appear in a cue payload).
pub fn write_webvtt(cues: &[Cue]) -> String {
    let mut out = String::from("WEBVTT\n");
    for cue in cues {
        out.push('\n');
        if let Some(identifier) = cue.identifier.as_ref().filter(|i| !i.contains("-->")) {
            out.push_str(&identifier.replace('\n', " "));
            out.push('\n');
        }
        out.push_str(&format!(
            "{} --> {}",
            format_time(cue.start_ms),
            format_time(cue.end_ms)
        ));
        if let Some(settings) = &cue.settings {
            out.push(' ');
            out.push_str(&settings.replace('\n', " "));
        }
        out.push('\n');
        let lines: Vec<String> = cue.text.lines().map(|l| l.replace("-->", "--&gt;")).collect();
        out.push_str(&join_lines(&lines));
        out.push('\n');
    }
    out
}

/// Entity and delimiter replacements in `webvtt_tag_replace` (`libavcodec/webvttdec.c:33-41`).
const TAG_REPLACE: [(&str, &str); 8] = [
    ("{", "\\{{}"),
    ("\\", "\\\u{2060}"),
    ("&gt;", ">"),
    ("&lt;", "<"),
    ("&lrm;", "\u{200E}"),
    ("&rlm;", "\u{200F}"),
    ("&amp;", "&"),
    ("&nbsp;", "\\h"),
];

/// Valid styling tags in `webvtt_valid_tags` (`libavcodec/webvttdec.c:42-49`), matched by prefix.
const VALID_TAGS: [(&str, &str); 6] = [
    ("i", "{\\i1}"),
    ("/i", "{\\i0}"),
    ("b", "{\\b1}"),
    ("/b", "{\\b0}"),
    ("u", "{\\u1}"),
    ("/u", "{\\u0}"),
];

/// Converts WebVTT cue payload text into ASS dialogue text (`webvtt_event_to_ass`, `libavcodec/webvttdec.c:51-95`).
pub(crate) fn event_to_ass(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let mut again = false;
        if b == b'<' {
            let Some(rel_gt) = bytes.get(i..).unwrap_or_default().iter().position(|&c| c == b'>') else {
                break;
            };
            let after_lt = bytes.get(i + 1..).unwrap_or_default();
            for (from, to) in VALID_TAGS {
                if after_lt.starts_with(from.as_bytes()) {
                    out.push_str(to);
                    break;
                }
            }
            i += rel_gt + 1;
            again = true;
        }
        let rest = bytes.get(i..).unwrap_or_default();
        for (from, to) in TAG_REPLACE {
            if rest.starts_with(from.as_bytes()) {
                out.push_str(to);
                i += from.len();
                again = true;
                break;
            }
        }
        if again {
            continue;
        }
        if b == b'\n' && i + 1 < bytes.len() {
            out.push_str("\\N");
            i += 1;
        } else if b == b'\r' {
            i += 1;
        } else {
            let mut end = i + 1;
            while let Some(&next) = bytes.get(end) {
                if matches!(next, b'<' | b'{' | b'\\' | b'&' | b'\r' | b'\n') {
                    break;
                }
                end += 1;
            }
            out.push_str(text.get(i..end).unwrap_or_default());
            i = end;
        }
    }
    out
}

fn webvtt_cues_with(cues: &[Cue], convert: impl Fn(&str) -> Option<String>) -> Option<Vec<Cue>> {
    cues.iter()
        .map(|cue| {
            let ass = event_to_ass(&cue.text);
            let trimmed = ass.trim_start_matches(' ');
            Some(Cue {
                start_ms: cue.start_ms,
                end_ms: cue.end_ms,
                text: convert(trimmed)?,
                identifier: None,
                settings: None,
                style: None,
            })
        })
        .collect()
}

/// Converts WebVTT cues through the FFmpeg decode -> encode pipeline (`webvtt_event_to_ass` ->
/// `ff_ass_split_dialog` leading-space trim -> `webvtt_encode_frame`). Re-encoding drops cue
/// identifiers and settings, matching FFmpeg.
#[must_use]
pub fn webvtt_cues_to_webvtt(cues: &[Cue]) -> Vec<Cue> {
    webvtt_cues_with(cues, |trimmed| Some(super::ass::webvtt_text(trimmed, &[], ""))).unwrap_or_default()
}

/// Converts WebVTT cues through `webvtt_event_to_ass` -> `ff_ass_split_dialog` -> `srtenc.c`.
#[must_use]
pub fn webvtt_cues_to_srt(cues: &[Cue]) -> Option<Vec<Cue>> {
    webvtt_cues_with(cues, |trimmed| super::ass::subrip_text(trimmed, &[], ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Subtitles {
        parse_webvtt(text.as_bytes()).expect("not malformed")
    }

    #[test]
    fn parse_webvtt_reads_header_notes_identifiers_settings_and_text() {
        let s = parse(
            "WEBVTT - title\nKind: captions\n\nNOTE a comment\nsecond line\n\nSTYLE\n::cue { color: red }\n\n1\n00:00.000 --> 00:01.000\nFirst\n\n00:01.000 --> 01:00:02.500 align:start line:0\nTwo\nlines\n",
        );
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        assert_eq!(s.cues.len(), 2);
        assert_eq!(s.cues[0].identifier.as_deref(), Some("1"));
        assert_eq!((s.cues[1].start_ms, s.cues[1].end_ms), (1000, 3_602_500));
        assert_eq!(s.cues[1].settings.as_deref(), Some("align:start line:0"));
        assert_eq!(s.cues[1].text, "Two\nlines");
    }

    #[test]
    fn parse_webvtt_without_the_signature_is_malformed_at_offset_zero() {
        for data in [
            &b"00:00.000 --> 00:01.000\nx\n"[..],
            b"",
            b"WEBVTTX\n\n",
            b"\n\nWEBVTT\n",
        ] {
            let m = parse_webvtt(data).expect_err("V01");
            assert_eq!(m.offset, 0);
        }
        assert!(parse_webvtt(b"\xEF\xBB\xBFWEBVTT\n\n").is_ok());
        assert!(parse_webvtt(b"WEBVTT\r\n\r\n").expect("valid").cues.is_empty());
    }

    #[test]
    fn parse_webvtt_bad_cues_are_dropped_with_a_warning() {
        // V02 end before start; a short timestamp; a 99999 hour cue; a block with no timing; one good cue.
        let s = parse(
            "WEBVTT\n\n00:02.000 --> 00:01.000\nback\n\n00:1.000 --> 00:02.000\nshort\n\n99999:00:00.000 --> 99999:00:01.000\nfar\n\nlost text\nmore\n\n00:03.000 --> 00:04.000\nok\n",
        );
        assert_eq!(s.cues.len(), 1);
        assert_eq!(s.cues[0].text, "ok");
        assert_eq!(s.warnings.len(), 4);
    }

    #[test]
    fn parse_webvtt_is_strict_about_minutes_seconds_and_milliseconds() {
        for bad in [
            "00:60.000",
            "00:00.1000",
            "00:00.10",
            "0:00.000",
            "00:00,000",
            "1:00:00:00.000",
        ] {
            assert!(time(bad.as_bytes()).is_none(), "{bad}");
        }
        assert_eq!(time(b"01:02:03.004"), Some(3_723_004));
        assert_eq!(time(b"02:03.004"), Some(123_004));
    }

    #[test]
    fn parse_webvtt_a_line_over_the_limit_is_malformed() {
        let mut data = b"WEBVTT\n\n00:00.000 --> 00:01.000\n".to_vec();
        data.extend(std::iter::repeat_n(b'x', 5000));
        assert_eq!(parse_webvtt(&data).expect_err("long line").offset, 32);
    }

    #[test]
    fn write_webvtt_uses_the_reference_layout_and_round_trips() {
        let cues = vec![
            Cue {
                start_ms: 500,
                end_ms: 1500,
                text: "Hello, SME".into(),
                identifier: None,
                settings: None,
                style: None,
            },
            Cue {
                start_ms: 3_600_000,
                end_ms: 3_601_000,
                text: "a --> b\n\nc".into(),
                identifier: Some("id".into()),
                settings: Some("position:50%".into()),
                style: None,
            },
        ];
        let text = write_webvtt(&cues);
        assert_eq!(
            text,
            "WEBVTT\n\n00:00.500 --> 00:01.500\nHello, SME\n\nid\n01:00:00.000 --> 01:00:01.000 position:50%\na --&gt; b\nc\n"
        );
        let back = parse_webvtt(text.as_bytes()).expect("valid");
        assert_eq!(back.cues.len(), 2);
        assert_eq!(back.cues[1].identifier.as_deref(), Some("id"));
    }

    #[test]
    fn event_to_ass_matches_webvttdec() {
        assert_eq!(
            event_to_ass("<i.cls>a</i> &lt;b&gt; &amp; &nbsp; &lrm;&rlm;"),
            "{\\i1}a{\\i0} <b> & \\h \u{200E}\u{200F}"
        );
        // Prefix match + case sensitivity in VALID_TAGS (`<br>` -> `<b>`, `<in>` -> `<i>`, `<I>` dropped).
        assert_eq!(
            event_to_ass("<br>x</b.c> <in>y</I> <v Speaker>z</v>"),
            "{\\b1}x{\\b0} {\\i1}y z"
        );
        // Unclosed `<` stops conversion immediately; `{` and `\` are escaped to avoid ASS overrides.
        assert_eq!(event_to_ass("a {\\b1}\\x < b"), "a \\{{}\\\u{2060}b1}\\\u{2060}x ");
        // `\r` dropped; non-final `\n` -> `\N`.
        assert_eq!(event_to_ass("one\r\ntwo\n"), "one\\Ntwo\n");
    }

    #[test]
    fn webvtt_cues_to_webvtt_drops_id_and_settings_and_preserves_trailing_spaces() {
        let cues = vec![Cue {
            start_ms: 1000,
            end_ms: 2000,
            text: "  <v Speaker><i>hi</i> &amp; bye  \r\nline2\t".into(),
            identifier: Some("id-1".into()),
            settings: Some("align:start".into()),
            style: None,
        }];
        let out = webvtt_cues_to_webvtt(&cues);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].identifier, None);
        assert_eq!(out[0].settings, None);
        // Two leading spaces trimmed (`ff_ass_split_dialog`), trailing spaces and tab kept.
        assert_eq!(out[0].text, "<i>hi</i> & bye  \nline2\t");
    }

    #[test]
    fn webvtt_cues_to_srt_matches_ffmpeg_rules() {
        let cues = vec![Cue {
            start_ms: 1000,
            end_ms: 2000,
            text: "  <v Speaker><i>it</i> <b.loud>b</b> &amp; &nbsp; {x} \\y\r\nend  ".into(),
            identifier: Some("id-1".into()),
            settings: Some("align:start".into()),
            style: None,
        }];
        let out = webvtt_cues_to_srt(&cues).expect("valid");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].identifier, None);
        assert_eq!(out[0].settings, None);
        assert_eq!(out[0].text, "<i>it</i> <b>b</b> & \\h \\{{}x} \\\u{2060}y\nend  ");
    }
}
