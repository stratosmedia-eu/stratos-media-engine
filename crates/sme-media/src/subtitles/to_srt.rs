// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2010  Aurelien Jacobs <aurel@gnuage.org>
// Copyright (c) 2015 Clément Bœsch <u pkh me>
// Copyright (c) 2012 Nicolas George <nicolas.george@normalesup.org>
// Copyright (c) 2012-2013 Clément Bœsch <u pkh me>
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the subtitle-to-SubRip conversion, 2026-10-30.
// Derived from: ffmpeg/libavformat/srtdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/srtenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/subtitles.c @ 1041abdc962f

//! Subtitle files to SubRip text: what `ffmpeg -i <file> -c:s srt <out>.srt` writes, for the files whose
//! output is **proven** to be the reference's. The conversion is a demuxer (the format's `read_header` and the
//! subtitle queue: sort by start time then position, fill negative durations from the next start, drop exact
//! duplicates), the decoder to ASS, the `srt` encoder and the `srt` muxer. Only the common part of that chain is
//! reproduced: plain text. A cue whose text has any markup, escape, entity or edge white space ([`is_plain`]), a
//! file the demuxer would read differently from this port (a doubtful number, timing line or encoding), or a
//! negative duration gives `None`, and the caller hands the command to FFmpeg. Nothing here recurses, every loop
//! advances, and the sizes are bounded by the caller's file limit.

use super::charset::{Charset, decode_utf16, utf16_bom, utf16_srt_line_starts_are_stable};
use super::probe::{self, AVPROBE_SCORE_EXTENSION, AVPROBE_SCORE_MAX, DemuxerProbe};
use super::{
    Subtitles, aqtitle, jacosub, lrc, microdvd, mpl2, mpsub, pjs, realtext, sami, scc, stl, subviewer, vplayer, webvtt,
};
use crate::limits::{MAX_PROBE_MEMORY_PER_FILE, MAX_SUBTITLE_CUES};

/// The longest line the reference reads (`char line[4096]` in `srt_read_header`): a longer one is cut there and its rest
/// read as the next line, so such a file goes to the reference.
const MAX_LINE_BYTES: usize = 4095;
/// Digits of one number in a timing line: more could overflow the reference's `int`.
const MAX_TIME_DIGITS: usize = 9;
/// The probe reads its lines into `char buf[64]`.
const PROBE_LINE_BYTES: usize = 63;

/// One subtitle event as the demuxer queues it and the muxer writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Start time in milliseconds.
    pub pts: i64,
    /// Duration in milliseconds, not negative.
    pub duration: i64,
    /// The text, lines joined with `\n`, plain ([`is_plain`]).
    pub text: Vec<u8>,
}

/// What a text is allowed to hold for the conversion to be the identity on it: valid UTF-8 lines that are not empty
/// and have no space or tab at either end, no `<`, `>`, `{`, `}`, `\` or `&` (markup, ASS override blocks and
/// escapes, entities) and no control character other than the line break. The decoder turns those into other
/// text, which this port does not model.
pub fn is_plain(text: &[u8]) -> bool {
    if text.is_empty() || std::str::from_utf8(text).is_err() {
        return false;
    }
    text.split(|&b| b == b'\n').all(|line| {
        let edge_space = |b: Option<&u8>| matches!(b, Some(b' ' | b'\t'));
        !line.is_empty()
            && !edge_space(line.first())
            && !edge_space(line.last())
            && line
                .iter()
                .all(|&b| b >= 0x20 && b != 0x7f && !matches!(b, b'<' | b'>' | b'{' | b'}' | b'\\' | b'&'))
    })
}

/// A queued event before the sort: the position is the sort tie-break (`cmp_pkt_sub_ts_pos`).
struct Queued {
    pos: u64,
    event: Event,
}

/// `ff_subtitles_queue_finalize`: sort by start then position; a negative duration (only [`finalize`]'s caller can
/// make one, and this port refuses it) would be filled from the next start; exact duplicates are dropped.
fn finalize(mut queued: Vec<Queued>) -> Vec<Event> {
    queued.sort_by(|a, b| a.event.pts.cmp(&b.event.pts).then(a.pos.cmp(&b.pos)));
    let mut out: Vec<Event> = Vec::with_capacity(queued.len());
    for item in queued {
        match out.last() {
            Some(last) if *last == item.event => {}
            _ => out.push(item.event),
        }
    }
    out
}

/// The text of the file the demuxer reads: a UTF-8 byte order mark skipped, UTF-16 (which the reference converts)
/// and NUL bytes (which stop its line reader) refused.
fn text_of(data: &[u8]) -> Option<&[u8]> {
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(data);
    let utf16 = data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]);
    (!utf16 && !data.contains(&0)).then_some(data)
}

/// `ff_subtitles_read_line` over a whole text: the lines (a line ends at CR, LF or CRLF and runs of CR before an LF
/// are swallowed), `None` for a line the reference's buffer would cut.
fn read_lines(data: &[u8], max: usize) -> Option<Vec<&[u8]>> {
    let mut lines = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let rest = data.get(at..)?;
        let len = rest
            .iter()
            .position(|&b| b == b'\r' || b == b'\n')
            .unwrap_or(rest.len());
        if len > max {
            return None;
        }
        lines.push(rest.get(..len)?);
        at += len;
        if at < data.len() {
            // The terminator the line ended on, then further CRs, then one LF.
            at += 1;
            while data.get(at) == Some(&b'\r') {
                at += 1;
            }
            if data.get(at) == Some(&b'\n') {
                at += 1;
            }
        }
        if lines.len() > MAX_SUBTITLE_CUES * 8 {
            return None;
        }
    }
    Some(lines)
}

/// `d+` at the start of `s`: the value and the rest, `None` without a digit or with too many.
fn digits(s: &[u8]) -> Option<(i64, &[u8])> {
    let n = s.iter().take_while(|b| b.is_ascii_digit()).count();
    if n == 0 || n > MAX_TIME_DIGITS {
        return None;
    }
    let value = s.get(..n)?.iter().fold(0i64, |acc, &b| acc * 10 + i64::from(b - b'0'));
    Some((value, s.get(n..)?))
}

/// `h:m:s[,.]ms` at the start of `s`, in milliseconds (the reference reads the fraction with `%d`, so `1,5` is 5).
fn clock(s: &[u8]) -> Option<(i64, &[u8])> {
    let (h, s) = digits(s)?;
    let s = s.strip_prefix(b":")?;
    let (m, s) = digits(s)?;
    let s = s.strip_prefix(b":")?;
    let (sec, s) = digits(s)?;
    let s = s.strip_prefix(b",").or_else(|| s.strip_prefix(b"."))?;
    let (ms, s) = digits(s)?;
    Some(((h * 3600 + m * 60 + sec) * 1000 + ms, s))
}

/// `get_event_info`: the start and the duration of a timing line. `Ok(None)` is a payload line; `Err` is a line this port
/// cannot tell from a timing line the way the reference does (it has an arrow, or something follows the end time).
fn timing(line: &[u8]) -> Result<Option<(i64, i64)>, ()> {
    let has_arrow = line.windows(3).any(|w| w == b"-->");
    let parsed = clock(line).and_then(|(start, rest)| {
        let rest = rest.strip_prefix(b" --> ")?;
        let (end, rest) = clock(rest)?;
        rest.iter().all(|&b| b == b' ').then_some((start, end - start))
    });
    match (parsed, has_arrow) {
        (Some(found), _) => Ok(Some(found)),
        (None, true) => Err(()),
        (None, false) => Ok(None),
    }
}

/// `strtol(line, &end, 10)` has read a number that is not negative.
fn starts_with_number(line: &[u8]) -> bool {
    let rest = line.iter().skip_while(|b| b.is_ascii_whitespace()).collect::<Vec<_>>();
    let (sign, digits_at) = match rest.first() {
        Some(b'-') => (-1, 1),
        Some(b'+') => (1, 1),
        _ => (1, 0),
    };
    let digit_run = rest.iter().skip(digits_at).take_while(|b| b.is_ascii_digit()).count();
    if digit_run == 0 {
        return false;
    }
    let nonzero = rest.iter().skip(digits_at).take(digit_run).any(|&&b| b != b'0');
    !(sign < 0 && nonzero)
}

/// The cached line is only a number (`strtol` consumed all of it).
fn standalone_number(line: &[u8]) -> bool {
    starts_with_number(line) && {
        let trimmed: Vec<u8> = line.iter().copied().skip_while(|b| b.is_ascii_whitespace()).collect();
        let body = trimmed
            .strip_prefix(b"+")
            .or_else(|| trimmed.strip_prefix(b"-"))
            .unwrap_or(&trimmed);
        !body.is_empty() && body.iter().all(u8::is_ascii_digit)
    }
}

/// `srt_probe` on a file of this shape: the first non-empty line is a number, the next a timing line.
fn srt_probe(data: &[u8]) -> bool {
    let first_content = data
        .iter()
        .position(|&b| b != b'\r' && b != b'\n')
        .unwrap_or(data.len());
    let Some(probe_lines) = data.get(first_content..).and_then(|d| read_lines(d, PROBE_LINE_BYTES)) else {
        return false;
    };
    let [number, time, ..] = probe_lines.as_slice() else {
        return false;
    };
    let digits_only = !number.is_empty() && number.len() <= 18 && number.iter().all(u8::is_ascii_digit);
    digits_only && matches!(timing(time), Ok(Some(_))) && time.first().is_some_and(u8::is_ascii_digit)
}

/// The events of a SubRip file as `srt_read_header` queues them, `None` when the file is not one this port reads the
/// way the reference does.
fn srt_events(data: &[u8]) -> Option<Vec<Event>> {
    let data = text_of(data)?;
    let lines = read_lines(data, MAX_LINE_BYTES)?;
    if !srt_probe(data) {
        return None;
    }
    let mut queued = Vec::new();
    let mut text: Vec<u8> = Vec::new();
    let mut cache: Vec<u8> = Vec::new();
    let mut current: Option<(i64, i64, u64)> = None;
    let mut offset = 0u64;
    let flush =
        |text: &mut Vec<u8>, cache: &mut Vec<u8>, ei: (i64, i64, u64), append_cache: bool, out: &mut Vec<Queued>| {
            if append_cache && !cache.is_empty() {
                text.extend_from_slice(cache);
                text.push(b'\n');
            }
            cache.clear();
            while text.last() == Some(&b'\n') {
                text.pop();
            }
            if !text.is_empty() {
                out.push(Queued {
                    pos: ei.2,
                    event: Event {
                        pts: ei.0,
                        duration: ei.1,
                        text: std::mem::take(text),
                    },
                });
            }
        };
    for line in &lines {
        let pos = offset;
        offset += line.len() as u64 + 1;
        if line.is_empty() {
            continue;
        }
        match timing(line).ok()? {
            None => {
                if current.is_none() {
                    continue;
                }
                if !cache.is_empty() {
                    text.extend_from_slice(&cache);
                    text.push(b'\n');
                    cache.clear();
                }
                if starts_with_number(line) {
                    cache = line.to_vec();
                } else {
                    text.extend_from_slice(line);
                    text.push(b'\n');
                }
            }
            Some((start, duration)) => {
                if let Some(ei) = current {
                    let append = text.is_empty() && !standalone_number(&cache);
                    flush(&mut text, &mut cache, ei, append, &mut queued);
                }
                current = Some((start, duration, pos));
            }
        }
        if queued.len() > MAX_SUBTITLE_CUES {
            return None;
        }
    }
    if let Some(ei) = current {
        flush(&mut text, &mut cache, ei, true, &mut queued);
    }
    if queued.iter().any(|q| q.event.duration < 0) {
        return None;
    }
    Some(finalize(queued))
}

/// Hours that still print as the reference prints them (`int` arithmetic on milliseconds): 100 hours.
const MAX_MUXER_MS: i64 = 360_000_000;

/// One packet as the `srt` muxer writes it (`srt_write_packet`): the index, the times, the text and a blank line.
/// `None` for a time the muxer prints differently (negative, or beyond [`MAX_MUXER_MS`]).
pub(crate) fn push_srt_packet(out: &mut Vec<u8>, index: usize, pts: i64, duration: i64, text: &[u8]) -> Option<()> {
    let end = pts.checked_add(duration)?;
    if !(0..=MAX_MUXER_MS).contains(&pts) || duration < 0 || end > MAX_MUXER_MS {
        return None;
    }
    let clock = |ms: i64| {
        format!(
            "{:02}:{:02}:{:02},{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        )
    };
    out.extend_from_slice(format!("{index}\n{} --> {}\n", clock(pts), clock(end)).as_bytes());
    out.extend_from_slice(text);
    out.extend_from_slice(b"\n\n");
    Some(())
}

/// The SubRip text the `srt` muxer writes for `events`. `None` for no event, or a text that is not plain.
pub fn write_srt(events: &[Event]) -> Option<Vec<u8>> {
    if events.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for (i, event) in events.iter().enumerate() {
        if !is_plain(&event.text) {
            return None;
        }
        push_srt_packet(&mut out, i + 1, event.pts, event.duration, &event.text)?;
    }
    Some(out)
}

/// A SubRip file as the reference converts it to SubRip.
pub fn from_srt(data: &[u8]) -> Option<Vec<u8>> {
    write_srt(&srt_events(data)?)
}

/// The text of an ASS dialogue the decoders made from plain text: `\N` ends a line and nothing else is escaped.
/// `None` for anything else (override blocks, other escapes, an empty line).
fn ass_lines(ass: &[u8]) -> Option<Vec<u8>> {
    let mut text = Vec::with_capacity(ass.len());
    let mut at = 0;
    while let Some(&byte) = ass.get(at) {
        if byte == b'\\' {
            if ass.get(at + 1) != Some(&b'N') {
                return None;
            }
            text.push(b'\n');
            at += 2;
        } else {
            text.push(byte);
            at += 1;
        }
    }
    is_plain(&text).then_some(text)
}

/// `av_rescale_q(value, from, 1/1000)` for a positive time base `num/den` seconds, rounding to nearest, halves up.
fn to_millis(value: i64, num: u64, den: u64) -> Option<i64> {
    let scaled = i128::from(value).checked_mul(1000)?.checked_mul(i128::from(num))?;
    let den = i128::from(den);
    i64::try_from((scaled + den / 2).div_euclid(den)).ok()
}

/// A MicroDVD file (the frame rate from the file, 23.976 without one) as the reference converts it. A `{DEFAULT}`
/// style line, which the encoder would turn into font tags, is left to the reference.
pub fn from_microdvd(data: &[u8]) -> Option<Vec<u8>> {
    if !microdvd::probe(data) {
        return None;
    }
    let parsed = microdvd::parse(data).ok()?;
    if parsed.default_style.is_some() {
        return None;
    }
    let tb = parsed.time_base;
    let mut events = Vec::with_capacity(parsed.cues.len());
    for cue in &parsed.cues {
        if cue.start_frame < 0 || cue.duration_frames < 0 {
            return None;
        }
        // The decoder timestamps in microseconds, the muxer rounds to milliseconds again.
        let start_us = to_micros(cue.start_frame, tb.num, tb.den)?;
        events.push(Event {
            pts: (start_us + 500).div_euclid(1000),
            duration: to_millis(cue.duration_frames, tb.num, tb.den)?,
            text: ass_lines(&cue.ass_text)?,
        });
    }
    write_srt(&events)
}

/// `av_rescale_q(value, from, 1/1000000)`, see [`to_millis`].
fn to_micros(value: i64, num: u64, den: u64) -> Option<i64> {
    let scaled = i128::from(value).checked_mul(1_000_000)?.checked_mul(i128::from(num))?;
    let den = i128::from(den);
    i64::try_from((scaled + den / 2).div_euclid(den)).ok()
}

/// A SAMI file as the reference converts it.
pub fn from_sami(data: &[u8]) -> Option<Vec<u8>> {
    if !sami::probe(data) {
        return None;
    }
    let parsed = sami::parse(data).ok()?;
    let mut events = Vec::with_capacity(parsed.cues.len());
    for cue in &parsed.cues {
        let Some(ass) = cue.ass_text.as_deref() else {
            // A blank paragraph (the usual end-of-text marker, `&nbsp;`) makes no dialogue: the decoder writes nothing and
            // the muxer never sees the event. Any other text the decoder refused is left to the reference.
            if is_blank_paragraph(&cue.text) {
                continue;
            }
            return None;
        };
        events.push(Event {
            pts: cue.start_ms,
            duration: cue.duration_ms,
            text: ass_lines(ass)?,
        });
    }
    write_srt(&events)
}

/// The text of a SAMI chunk is nothing but tags, white space and `&nbsp;`.
fn is_blank_paragraph(text: &[u8]) -> bool {
    const NBSP: &[u8] = b"&nbsp;";
    let mut at = 0;
    let mut in_tag = false;
    while let Some(&byte) = text.get(at) {
        if in_tag {
            in_tag = byte != b'>';
            at += 1;
        } else if byte == b'<' {
            in_tag = true;
            at += 1;
        } else if text
            .get(at..at + NBSP.len())
            .is_some_and(|word| word.eq_ignore_ascii_case(NBSP))
        {
            at += NBSP.len();
        } else if byte.is_ascii_whitespace() {
            at += 1;
        } else {
            return false;
        }
    }
    !in_tag
}

/// `sscanf`'s `%c` after the digits of a probe: the byte at `at`.
fn byte_at(data: &[u8], at: usize) -> Option<u8> {
    data.get(at).copied()
}

/// The data after a UTF-8 byte order mark, if there is one (every probe below skips it or fails on it).
fn skip_bom(data: &[u8]) -> &[u8] {
    data.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(data)
}

/// `webvtt_probe`: the signature, then the end of the data or white space.
fn webvtt_probe(data: &[u8]) -> bool {
    let data = skip_bom(data);
    data.starts_with(b"WEBVTT")
        && data
            .get(6)
            .is_none_or(|b| matches!(b, 0 | b'\n' | b'\r' | b'\t' | b' '))
}

/// `[digits][digits]c` or `[digits][]c` at the start of a line, `c` any character (`mpl2_probe`).
fn mpl2_line(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"[") else {
        return false;
    };
    let Some((_, rest)) = digits(rest) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(b"][") else {
        return false;
    };
    let rest = match digits(rest) {
        Some((_, after)) => after,
        None => rest,
    };
    rest.strip_prefix(b"]").is_some_and(|after| !after.is_empty())
}

/// `mpl2_probe`: the first two lines are MPL2 lines and the file goes on after them.
fn mpl2_probe(data: &[u8]) -> bool {
    let data = skip_bom(data);
    let mut parts = data.split(|&b| b == b'\n');
    let (Some(first), Some(second), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let strip = |l: &[u8]| l.strip_suffix(b"\r").unwrap_or(l).to_vec();
    // `%c` may be the line break itself, so a line holding only the brackets counts as long as the text of the file goes on.
    [first, second]
        .iter()
        .all(|l| mpl2_line(&[&strip(l)[..], b"\n"].concat()))
}

/// `vplayer_probe`: `h:mm:ss` or `h:mm:ss.ff`, then `:`, a space or `=`, at the very start of the file.
fn vplayer_probe(data: &[u8]) -> bool {
    fn run(s: &[u8], max: usize) -> Option<&[u8]> {
        let n = s.iter().take_while(|b| b.is_ascii_digit()).count();
        if (1..=max).contains(&n) { s.get(n..) } else { None }
    }
    let Some(rest) = run(data, 3).and_then(|r| r.strip_prefix(b":")) else {
        return false;
    };
    let Some(rest) = run(rest, 2).and_then(|r| r.strip_prefix(b":")) else {
        return false;
    };
    let Some(rest) = run(rest, 2) else {
        return false;
    };
    let rest = match rest.strip_prefix(b".").and_then(|r| run(r, 2)) {
        Some(after) => after,
        None => rest,
    };
    matches!(byte_at(rest, 0), Some(b':' | b' ' | b'='))
}

/// `pjs_probe`: `start,end,` and a text in quotes on the first line.
fn pjs_probe(data: &[u8]) -> bool {
    let line = data.split(|&b| b == b'\r' || b == b'\n').next().unwrap_or_default();
    let Some((_, rest)) = digits(line) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(b",") else {
        return false;
    };
    let Some((_, rest)) = digits(rest) else {
        return false;
    };
    rest.strip_prefix(b",\"").is_some_and(|text| text.contains(&b'"')) && !line.starts_with(b"\xEF\xBB\xBF")
}

/// `lrc_probe`: the first non-empty line opens with a time stamp or a known tag.
fn lrc_probe(data: &[u8]) -> bool {
    let data = skip_bom(data);
    let start = data
        .iter()
        .position(|&b| b != b'\n' && b != b'\r')
        .unwrap_or(data.len());
    let Some(rest) = data.get(start..).and_then(|d| d.strip_prefix(b"[")) else {
        return false;
    };
    let stamp = digits(rest)
        .and_then(|(_, r)| r.strip_prefix(b":"))
        .and_then(|r| digits(r))
        .and_then(|(_, r)| r.strip_prefix(b"."))
        .and_then(|r| digits(r))
        .is_some_and(|(_, r)| r.starts_with(b"]"));
    stamp
        || [&b"offset:"[..], b"ti:", b"al:", b"ar:", b"au:", b"by:", b"re:", b"ve:"]
            .iter()
            .any(|t| rest.starts_with(t))
}

/// `aqt_probe`: `-->> N` at the start of the file.
fn aqtitle_probe(data: &[u8]) -> bool {
    data.strip_prefix(b"-->> ").is_some_and(|rest| digits(rest).is_some())
}

/// `subviewer_probe`: a timing line or the `[INFORMATION]` header at the start.
fn subviewer_probe(data: &[u8]) -> bool {
    skip_bom(data).starts_with(b"[INFORMATION]")
}

/// `subviewer1_probe`: the script marker anywhere in the probed bytes.
fn subviewer1_probe(data: &[u8]) -> bool {
    data.windows(30).any(|w| w == b"******** START SCRIPT ********")
}

/// How a reader's line break shows in the text it returns.
#[derive(Clone, Copy)]
enum Breaks {
    /// Lines are joined with `\n` already.
    Newline,
    /// `\N`, as in ASS.
    AssN,
    /// `|`.
    Pipe,
}

/// The events of a reader whose cues are in milliseconds, `None` for a cue this port does not convert.
fn from_cues(read: Result<Subtitles, crate::malformed::Malformed>, breaks: Breaks) -> Option<Vec<u8>> {
    let subtitles = read.ok()?;
    // A skipped line, a dropped cue (the last cue of some formats has no end, which the reference writes as a wrapped
    // 32-bit duration) or replaced bytes: not modelled here.
    if !subtitles.warnings.is_empty() {
        return None;
    }
    let mut events = Vec::with_capacity(subtitles.cues.len());
    for cue in &subtitles.cues {
        let text = match breaks {
            Breaks::Newline => cue.text.clone().into_bytes(),
            Breaks::AssN => ass_lines(cue.text.as_bytes())?,
            Breaks::Pipe => {
                if cue.text.contains('\n') {
                    return None;
                }
                cue.text.replace('|', "\n").into_bytes()
            }
        };
        events.push(Event {
            pts: i64::try_from(cue.start_ms).ok()?,
            duration: i64::try_from(cue.end_ms.checked_sub(cue.start_ms)?).ok()?,
            text,
        });
    }
    write_srt(&events)
}

/// A WebVTT file as the reference converts it.
pub fn from_webvtt(data: &[u8]) -> Option<Vec<u8>> {
    webvtt_probe(data).then(|| from_cues(webvtt::parse_webvtt(data), Breaks::Newline))?
}

/// An MPL2 file as the reference converts it.
pub fn from_mpl2(data: &[u8]) -> Option<Vec<u8>> {
    mpl2_probe(data).then(|| from_cues(mpl2::parse_mpl2(data), Breaks::AssN))?
}

/// A VPlayer file as the reference converts it.
pub fn from_vplayer(data: &[u8]) -> Option<Vec<u8>> {
    vplayer_probe(data).then(|| from_cues(vplayer::parse_vplayer(data), Breaks::Pipe))?
}

/// A PJS file as the reference converts it.
pub fn from_pjs(data: &[u8]) -> Option<Vec<u8>> {
    pjs_probe(data).then(|| from_cues(pjs::parse_pjs(data), Breaks::Pipe))?
}

/// An LRC file as the reference converts it.
pub fn from_lrc(data: &[u8]) -> Option<Vec<u8>> {
    lrc_probe(data).then(|| from_cues(lrc::parse_lrc(data).map(|l| l.subtitles), Breaks::Newline))?
}

/// An AQTitle file as the reference converts it.
pub fn from_aqtitle(data: &[u8]) -> Option<Vec<u8>> {
    aqtitle_probe(data).then(|| from_cues(aqtitle::parse_aqtitle(data), Breaks::Newline))?
}

/// A SubViewer 2 file as the reference converts it.
pub fn from_subviewer(data: &[u8]) -> Option<Vec<u8>> {
    (subviewer_probe(data) && !subviewer1_probe(data))
        .then(|| from_cues(subviewer::parse_subviewer(data), Breaks::Newline))?
}

/// A SubViewer 1 file as the reference converts it.
pub fn from_subviewer1(data: &[u8]) -> Option<Vec<u8>> {
    subviewer1_probe(data).then(|| from_cues(subviewer::parse_subviewer1(data), Breaks::Pipe))?
}

/// `srt_probe` (`libavformat/srtdec.c:34-64`) score (`100` or `0`).
fn srt_probe_score(data: &[u8]) -> u8 {
    let mut s = probe::c_str(data);
    s = s.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(s);
    while matches!(s.first(), Some(b'\r' | b'\n')) {
        s = s.get(1..).unwrap_or_default();
    }
    let inc1 = probe::next_line_start(s);
    let line1 = s.get(..inc1).unwrap_or(s);
    let Some((index, _)) = probe::strtol_base10(line1) else {
        return 0;
    };
    if index < 0 {
        return 0;
    }
    s = s.get(inc1..).unwrap_or_default();
    let inc2 = probe::next_line_start(s);
    let mut line2 = s.get(..inc2).unwrap_or(s);
    line2 = line2.strip_prefix(b"-").unwrap_or(line2);
    if !line2.first().is_some_and(u8::is_ascii_digit) {
        return 0;
    }
    if !line2.windows(5).any(|w| w == b" --> ") {
        return 0;
    }
    fn scan_hms(input: &[u8]) -> Option<&[u8]> {
        let (_, r) = probe::scan_c_int(input, None)?;
        let r = r.strip_prefix(b":")?;
        let (_, r) = probe::scan_c_int(r, None)?;
        let r = r.strip_prefix(b":")?;
        probe::scan_c_int(r, None).map(|(_, tail)| tail)
    }
    let Some(r) = scan_hms(line2) else {
        return 0;
    };
    let Some(r) = r.strip_prefix(b",").or_else(|| r.strip_prefix(b".")) else {
        return 0;
    };
    let Some((_, r)) = probe::scan_c_int(r, None) else {
        return 0;
    };
    let Some(r) = r.strip_prefix(b" --> ") else {
        return 0;
    };
    let Some(r) = scan_hms(r) else {
        return 0;
    };
    let Some(r) = r.strip_prefix(b",").or_else(|| r.strip_prefix(b".")) else {
        return 0;
    };
    if probe::scan_c_int(r, None).is_some() {
        AVPROBE_SCORE_MAX
    } else {
        0
    }
}

/// `vplayer_probe` (`libavformat/vplayerdec.c`) score (`100` or `0`).
fn vplayer_probe_score(data: &[u8]) -> u8 {
    let s = probe::c_str(data);
    let Some((_, rest)) = probe::scan_c_int(s, Some(3)) else {
        return 0;
    };
    let Some(rest) = rest.strip_prefix(b":") else {
        return 0;
    };
    let Some((_, rest)) = probe::scan_c_int(rest, Some(2)) else {
        return 0;
    };
    let Some(rest) = rest.strip_prefix(b":") else {
        return 0;
    };
    let Some((_, rest)) = probe::scan_c_int(rest, Some(2)) else {
        return 0;
    };
    let with_frac = rest
        .strip_prefix(b".")
        .and_then(|r| probe::scan_c_int(r, Some(2)))
        .and_then(|(_, r)| r.first().copied())
        .is_some_and(|c| matches!(c, b':' | b' ' | b'='));
    if with_frac || rest.first().is_some_and(|&c| matches!(c, b':' | b' ' | b'=')) {
        AVPROBE_SCORE_MAX
    } else {
        0
    }
}

/// `lrc_probe` (`libavformat/lrcdec.c`) score (`50`, `40`, `5`, or `0`).
fn lrc_probe_score(data: &[u8]) -> u8 {
    let mut s = skip_bom(data);
    while matches!(s.first(), Some(b'\n' | b'\r')) {
        s = s.get(1..).unwrap_or_default();
    }
    let Some(rest) = s.strip_prefix(b"[") else {
        return 0;
    };
    if rest.starts_with(b"offset:") {
        return 40;
    }
    if let Some((_, r)) = probe::scan_c_int(rest, None)
        && let Some(r) = r.strip_prefix(b":")
        && let Some((_, r)) = probe::scan_c_uint(r, None)
        && let Some(r) = r.strip_prefix(b".")
        && let Some((_, r)) = probe::scan_c_uint(r, None)
        && r.starts_with(b"]")
    {
        return 50;
    }
    if [&b"ti:"[..], b"al:", b"ar:", b"au:", b"by:", b"re:", b"ve:"]
        .iter()
        .any(|tag| rest.starts_with(tag))
    {
        return 40;
    }
    5
}

/// `subviewer_probe` (`libavformat/subviewerdec.c`) score (`50`, `33`, or `0`).
fn subviewer_probe_score(data: &[u8]) -> u8 {
    let s = skip_bom(probe::c_str(data));
    fn scan_hmsf(input: &[u8]) -> Option<&[u8]> {
        let (_, r) = probe::scan_c_uint(input, None)?;
        let r = r.strip_prefix(b":")?;
        let (_, r) = probe::scan_c_uint(r, None)?;
        let r = r.strip_prefix(b":")?;
        let (_, r) = probe::scan_c_uint(r, None)?;
        let r = r.strip_prefix(b".")?;
        probe::scan_c_uint(r, None).map(|(_, tail)| tail)
    }
    if let Some(r) = scan_hmsf(s)
        && let Some(r) = r.strip_prefix(b",")
        && let Some(r) = scan_hmsf(r)
        && !r.is_empty()
    {
        return AVPROBE_SCORE_EXTENSION;
    }
    if s.starts_with(b"[INFORMATION]") {
        return AVPROBE_SCORE_MAX / 3;
    }
    0
}

fn webvtt_probe_score(data: &[u8]) -> u8 {
    if webvtt_probe(probe::c_str(data)) {
        AVPROBE_SCORE_MAX
    } else {
        0
    }
}

fn sami_probe_score(data: &[u8]) -> u8 {
    if sami::probe(data) { AVPROBE_SCORE_MAX } else { 0 }
}

fn microdvd_probe_score(data: &[u8]) -> u8 {
    if microdvd::probe(probe::c_str(data)) {
        AVPROBE_SCORE_MAX
    } else {
        0
    }
}

fn mpl2_probe_score(data: &[u8]) -> u8 {
    if mpl2_probe(probe::c_str(data)) {
        AVPROBE_SCORE_MAX
    } else {
        0
    }
}

fn pjs_probe_score(data: &[u8]) -> u8 {
    if pjs_probe(probe::c_str(data)) {
        AVPROBE_SCORE_MAX
    } else {
        0
    }
}

fn aqtitle_probe_score(data: &[u8]) -> u8 {
    if probe::c_str(data)
        .strip_prefix(b"-->> ")
        .and_then(|r| probe::scan_c_int(r, None))
        .is_some()
    {
        AVPROBE_SCORE_EXTENSION
    } else {
        0
    }
}

fn subviewer1_probe_score(data: &[u8]) -> u8 {
    if subviewer1_probe(probe::c_str(data)) {
        AVPROBE_SCORE_EXTENSION
    } else {
        0
    }
}

fn realtext_probe_score(data: &[u8]) -> u8 {
    if realtext::probe(probe::c_str(data)) {
        AVPROBE_SCORE_EXTENSION
    } else {
        0
    }
}

fn scc_probe_score(data: &[u8]) -> u8 {
    if scc::probe(probe::c_str(data)) {
        AVPROBE_SCORE_MAX
    } else {
        0
    }
}

/// Subtitle demuxers competing under `av_probe_input_buffer2` / `av_probe_input_format3`.
const SUBTITLE_DEMUXERS: &[DemuxerProbe] = &[
    DemuxerProbe {
        name: "srt",
        extensions: &[],
        probe: srt_probe_score,
    },
    DemuxerProbe {
        name: "webvtt",
        extensions: &["vtt", "webvtt"],
        probe: webvtt_probe_score,
    },
    DemuxerProbe {
        name: "sami",
        extensions: &["smi", "sami"],
        probe: sami_probe_score,
    },
    DemuxerProbe {
        name: "microdvd",
        extensions: &[],
        probe: microdvd_probe_score,
    },
    DemuxerProbe {
        name: "mpl2",
        extensions: &["txt", "mpl2"],
        probe: mpl2_probe_score,
    },
    DemuxerProbe {
        name: "vplayer",
        extensions: &["txt"],
        probe: vplayer_probe_score,
    },
    DemuxerProbe {
        name: "pjs",
        extensions: &["pjs"],
        probe: pjs_probe_score,
    },
    DemuxerProbe {
        name: "lrc",
        extensions: &[],
        probe: lrc_probe_score,
    },
    DemuxerProbe {
        name: "aqtitle",
        extensions: &["aqt"],
        probe: aqtitle_probe_score,
    },
    DemuxerProbe {
        name: "subviewer",
        extensions: &["sub"],
        probe: subviewer_probe_score,
    },
    DemuxerProbe {
        name: "subviewer1",
        extensions: &["sub"],
        probe: subviewer1_probe_score,
    },
    DemuxerProbe {
        name: "stl",
        extensions: &["stl"],
        probe: stl::probe_score,
    },
    DemuxerProbe {
        name: "mpsub",
        extensions: &["sub"],
        probe: mpsub::probe_score,
    },
    DemuxerProbe {
        name: "jacosub",
        extensions: &[],
        probe: jacosub::probe_score,
    },
    DemuxerProbe {
        name: "realtext",
        extensions: &[],
        probe: realtext_probe_score,
    },
    DemuxerProbe {
        name: "scc",
        extensions: &[],
        probe: scc_probe_score,
    },
    DemuxerProbe {
        name: "ass",
        extensions: &[],
        probe: probe::ass_probe_score,
    },
];

/// A Spruce STL file as the reference converts it.
pub fn from_stl(data: &[u8]) -> Option<Vec<u8>> {
    if data.starts_with(b"ID3") {
        return None;
    }
    let body = text_of(data)?;
    if probe::has_unsafe_control_bytes(body) {
        return None;
    }
    // `stl_probe` skips a UTF-8 BOM whereas `stl_read_header` uses `ff_get_line` directly: if line 1 after the BOM is a
    // cue, the reference fails to parse line 1 while `parse_stl` would keep it.
    if data.starts_with(&[0xEF, 0xBB, 0xBF])
        && !matches!(body.first(), Some(b'\r' | b'\n' | b'$'))
        && !body.starts_with(b"//")
    {
        return None;
    }
    let (detected, _) = probe::detect("stl", data, SUBTITLE_DEMUXERS)?;
    if detected != "stl" {
        return None;
    }
    let lines = read_lines(body, MAX_LINE_BYTES)?;
    if lines
        .iter()
        .any(|line| stl::matches_cue(line) != stl::c_get_pts_matches(line))
    {
        return None;
    }
    from_cues(stl::parse_stl(data), Breaks::Newline)
}

/// `mpsubdec.c` reads header/timing lines into `char line[1024]` (`1023` payload bytes).
const MPSUB_MAX_LINE_BYTES: usize = 1023;

/// An MPSub (`.sub`) file as the reference converts it.
pub fn from_mpsub(data: &[u8]) -> Option<Vec<u8>> {
    // `mpsub_probe` and `mpsub_read_header` (`ff_get_line`) do not skip a UTF-8 BOM, whereas `Lines::new` does.
    if data.starts_with(b"ID3") || data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return None;
    }
    let body = text_of(data)?;
    // `ff_subtitles_read_chunk` preserves standalone `\r` in cue payloads while `Lines::new` splits on `\r`.
    if probe::has_unsafe_control_bytes(body) || probe::has_standalone_cr(body) {
        return None;
    }
    let (detected, _) = probe::detect("sub", data, SUBTITLE_DEMUXERS)?;
    if detected != "mpsub" {
        return None;
    }
    read_lines(body, MPSUB_MAX_LINE_BYTES)?;
    let (subtitles, shift_exact_ms) = mpsub::parse_mpsub_checked(data).ok()?;
    if !shift_exact_ms {
        return None;
    }
    from_cues(Ok(subtitles), Breaks::Newline)
}

/// A JACOsub (`.jss`) file as the reference converts it.
pub fn from_jacosub(data: &[u8]) -> Option<Vec<u8>> {
    let (detected, _) = probe::detect("jss", data, SUBTITLE_DEMUXERS)?;
    if detected != "jacosub" {
        return None;
    }
    let (subtitles, exact) = jacosub::parse_jacosub_checked(data).ok()?;
    if !exact {
        return None;
    }
    from_cues(Ok(subtitles), Breaks::AssN)
}

/// A format's converter.
type Converter = fn(&[u8]) -> Option<Vec<u8>>;

/// What `-i <file> -c:s srt` writes for a subtitle file with the extension `extension` (lower case, without the dot), or
/// `None` when this port cannot prove it equals the reference's output (the caller hands the command to FFmpeg).
/// `declared_utf8` is `-sub_charenc UTF-8`: the reference then recodes the text, which for UTF-8 input changes nothing
/// as long as every byte of the file is valid UTF-8.
///
/// FFmpeg picks the demuxer from the content, so a format is served only when no other format of the same extension
/// reads the file too.
pub fn convert(extension: &str, data: &[u8], declared_utf8: bool) -> Option<Vec<u8>> {
    let charset = if declared_utf8 {
        Charset::Utf8
    } else {
        Charset::Automatic
    };
    convert_with_charset(extension, data, charset)
}

/// Convert external subtitles with the optional decoder charset. SubRip can demux UTF-16 BOMs.
/// Legacy charset recoding runs after SubRip packetization, where the reference's `recode_subtitle` runs.
pub fn convert_with_charset(extension: &str, data: &[u8], charset: Charset) -> Option<Vec<u8>> {
    let utf16 = if let Some((little_endian, body)) = utf16_bom(data) {
        if extension != "srt" {
            return None;
        }
        let decoded = decode_utf16(body, little_endian)?;
        if !utf16_srt_line_starts_are_stable(&decoded) {
            return None;
        }
        Some(decoded)
    } else {
        None
    };
    let data = utf16.as_deref().unwrap_or(data);
    if charset == Charset::Utf8 {
        std::str::from_utf8(data).ok()?;
    }
    if !matches!(charset, Charset::Automatic | Charset::Utf8) {
        if extension != "srt" {
            return None;
        }
        let mut events = srt_events(data)?;
        let mut recoded_bytes = 0u64;
        for event in &mut events {
            event.text = charset.recode(&event.text)?;
            recoded_bytes += event.text.len() as u64;
            if recoded_bytes > MAX_PROBE_MEMORY_PER_FILE {
                return None;
            }
        }
        return write_srt(&events);
    }
    let candidates: &[Converter] = match extension {
        "srt" => &[from_srt],
        "vtt" => &[from_webvtt],
        "smi" | "sami" => &[from_sami],
        "lrc" => &[from_lrc],
        "aqt" => &[from_aqtitle],
        "pjs" => &[from_pjs],
        "sub" => &[from_microdvd, from_subviewer, from_subviewer1, from_mpsub],
        "txt" => &[from_mpl2, from_vplayer],
        "stl" => &[from_stl],
        "jss" => &[from_jacosub],
        _ => return None,
    };
    let mut found = candidates.iter().filter_map(|read| read(data));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_rules() {
        assert!(is_plain(b"one\ntwo"));
        assert!(is_plain("\u{e9} \u{20ac}".as_bytes()));
        for bad in [
            &b""[..],
            b"a\n\nb",
            b" a",
            b"a ",
            b"<i>a",
            b"{\\an8}a",
            b"a\\Nb",
            b"a&amp;",
            b"\xff",
        ] {
            assert!(!is_plain(bad), "{bad:?}");
        }
    }

    #[test]
    fn srt_with_text_after_the_index_keeps_the_text() {
        let out = from_srt(b"1\n00:00:01,000 --> 00:00:02,500\nHello\nworld\n\n2\n00:00:03,000 --> 00:00:04,000\nA\n")
            .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "1\n00:00:01,000 --> 00:00:02,500\nHello\nworld\n\n2\n00:00:03,000 --> 00:00:04,000\nA\n\n"
        );
    }

    #[test]
    fn events_sort_by_start_and_milliseconds_read_as_a_number() {
        let out =
            from_srt(b"2\n00:00:05,000 --> 00:00:06,000\nlater\n\n1\n00:00:01,5 --> 00:00:02,000\nearlier\n").unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("1\n00:00:01,005 --> 00:00:02,000\nearlier\n"));
    }

    #[test]
    fn doubtful_input_is_refused() {
        assert!(from_srt(b"").is_none());
        assert!(from_srt(b"1\n00:00:01,000 --> 00:00:02,000 X1:1 X2:2 Y1:3 Y2:4\nhi\n").is_none());
        assert!(from_srt(b"1\n00:00:01,000 --> 00:00:02,000\n<i>hi</i>\n").is_none());
        assert!(from_srt(b"\xff\xfe1\x00").is_none());
        assert!(from_srt(b"1\n00:00:05,000 --> 00:00:02,000\nbackwards\n").is_none());
    }

    #[test]
    fn stl_probe_ties_and_edge_cases() {
        assert!(from_stl(b"00:00:01:00 , 00:00:02:00 , hi\n").is_none());
        assert!(from_stl(b"\n00:00:01:00 , 00:00:02:00 , hi\n").is_none());
        assert!(from_stl(b"  00:00:01:00 , 00:00:02:00 , hi\n").is_none());
        assert!(from_stl(b"100:00:01:00 , 00:00:02:00 , hi\n").is_none());
        assert!(from_stl(b"\xEF\xBB\xBF00:00:01:00 , 00:00:02:00 , hi\n").is_none());
        assert!(from_stl(b"$FontName = A\n-1:00:01:00 , 00:00:02:00 , hi\n").is_none());
        assert!(from_stl(b"$FontName = A\n00: 1:02:03 , 00:00:04:00 , hi\n").is_none());
        assert!(from_stl(b"$FontName = A\x0b\n00:00:01:00 , 00:00:02:00 , hi\n").is_none());
        assert!(from_stl(b"ID3\x03\x00\x00\x00\x00\x00\x10$FontName = A\n00:00:01:00 , 00:00:02:00 , hi\n").is_none());
        assert!(from_stl(b"$FontName = A\n00:00:05:00 , 00:00:02:00 , last\n").is_none());
        assert!(from_stl(b"// c\n00:00:01:00 , 00:00:02:00 , hi\n").is_some());
        assert!(from_stl(b"\xEF\xBB\xBF$FontName = A\n00:00:01:00 , 00:00:02:00 , hi\n").is_some());
    }

    #[test]
    fn mpsub_probe_ties_and_edge_cases() {
        assert!(from_mpsub(b"10 20\nhi\n\n").is_none());
        assert!(from_mpsub(b"FORMAT=25\n10 20\nhi\n\n").is_none());
        assert!(from_mpsub(b"\xEF\xBB\xBFFORMAT=TIME\n10 20\nhi\n\n").is_none());
        assert!(from_mpsub(b"FORMAT=TIME\n\xEF\xBB\xBF10 20\nhi\n\n").is_none());
        assert!(from_mpsub(b"FORMAT=TIME\n10 20\na\rb\n\n").is_none());
        assert!(from_mpsub(b"FORMAT=TIME\n1 0.5\nhalf\n\n").is_none());
        assert!(from_mpsub(b"FORMAT=TIME\n******** START SCRIPT ********\n10 20\nhi\n\n").is_none());
        assert!(from_mpsub(b"[Script Info]\nFORMAT=TIME\n10 20\nhi\n\n").is_none());
        assert!(from_mpsub(b"FORMAT=TIME\nFORMAT=24\n10 1\na\n\n-15 1\nb\n\n").is_none());
        assert!(from_mpsub(b"FORMAT=TIME\n10 20\nhi\n\n").is_some());
        assert!(from_mpsub(b"FORMAT=TIME\r\n10 20\r\nhi\r\n\r\n").is_some());
        assert!(from_mpsub(b"FORMAT=TIME\nFORMAT=25\n25 25\nhi\n\n").is_some());
    }

    #[test]
    fn jacosub_probe_ties_and_edge_cases() {
        assert!(from_jacosub(b"0:00:01.00 0:00:02.00 - hi\n").is_none());
        assert!(from_jacosub(b"\xEF\xBB\xBF# c\n@30 @60 - hi\n").is_none());
        assert!(from_jacosub(b"# c\r\n@30 @60 - hi\r\n").is_none());
        assert!(from_jacosub(b"# c\n@30 @60 - \\Iitalic\\i\n").is_none());
        assert!(from_jacosub(b"# c\n@30 @60 VB - top\n").is_none());
        assert!(from_jacosub(b"# c\n@30 @60 - date \\D\n").is_none());
        assert!(from_jacosub(b"# c\n@30 @60 - col \\C1ok\n").is_none());
        assert!(from_jacosub(b"# c\n0:00:01.00\t0:00:02.00\t- tab\n").is_none());
        assert!(from_jacosub(b"# c\n@90 @30 - back\n").is_none());
        assert!(from_jacosub(b"#SHIFT -2.0\n@30 @90 - negstart\n").is_none());
        assert!(from_jacosub(b"# c\n0:00:05.00 0:00:02.00 - lastneg\n").is_none());
        assert!(from_jacosub(b"# c\n@30 @60 - ok\n").is_some());
        assert!(from_jacosub(b"# c\n0:00:01.00 0:00:02.00 - ok\n").is_some());
        assert!(from_jacosub(b"@30 @60 - ok\n").is_some());
    }
}
