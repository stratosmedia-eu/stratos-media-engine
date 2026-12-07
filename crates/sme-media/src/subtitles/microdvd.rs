// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) 2010  Aurelien Jacobs <aurel@gnuage.org>
// Copyright (c) 2012 Clément Bœsch <u pkh me>
// Copyright (c) Stratos Contributors. Modified: ported to Rust as a MicroDVD reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/microdvddec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/microdvddec.c @ 1041abdc962f

//! MicroDVD `{start}{end}` subtitles: what `microdvd_probe` and `microdvd_read_header` make of a file (events in
//! frames, the frame rate line, the `{DEFAULT}{}` style line) and what the MicroDVD decoder makes of each event's text
//! (style tags converted to ASS override tags).
//!
//! The C code works on NUL-terminated byte strings; this port works on bytes too, so a text that is not UTF-8 comes out
//! byte for byte as FFmpeg writes it. Differences, all on purpose: a frame-rate token written as a hexadecimal float
//! (`0x19`) is refused with [`Malformed`] (the C `sscanf` would accept it; no real file does that), and the ASS header
//! FFmpeg derives from the `{DEFAULT}{}` line is not built here (the raw line is kept in
//! [`MicrodvdSubtitles::default_style`]).

use crate::{malformed::Malformed, probe::Rational};

/// Longest stored part of a line: `MAX_LINESIZE` (2048) of the demuxer minus the terminating NUL. `ff_get_line` drops the
/// rest of a longer line, so this is a truncation, not an error.
const MAX_LINE_BYTES: usize = 2047;
/// Longest ASS text of one event: the decoder prints into an `AVBPrint` limited to 2048 bytes, so 2047 are kept.
const MAX_ASS_TEXT_BYTES: usize = 2047;
/// A style tag `{y:...}` is read for at most 256 bytes from its `{` (the decoder's `s - start < 256`).
const MAX_STYLE_TAG_SPAN: usize = 256;
/// Digits of a frame rate token (`%6lf`).
const FRAME_RATE_TOKEN_BYTES: usize = 6;
/// Default frame rate when the file has none: 23.976 fps (`{ 2997, 125 }` in the demuxer).
const DEFAULT_FRAME_RATE: Rational = Rational { num: 2997, den: 125 };
/// The UTF-8 byte order mark, skipped at the start of every line like the demuxer does.
const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
/// The order of the decoder's tag table (`MICRODVD_TAGS`): colour, font, size, charset, style, persistent style,
/// position, coordinates.
const TAG_KEYS: &[u8; 8] = b"cfshyYpo";
/// Style letters of `y`/`Y`: italic, bold, underline, strike-through (`MICRODVD_STYLES`).
const STYLE_KEYS: &[u8; 4] = b"ibus";
/// Number of tag slots.
const TAG_COUNT: usize = 8;

/// A MicroDVD event in frame units with its text converted to ASS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrodvdCue {
    /// Start frame (the demuxer's packet `pts`).
    pub start_frame: i64,
    /// Duration in frames (the packet `duration`); negative only for the last event when it has no end frame.
    pub duration_frames: i64,
    /// What the MicroDVD decoder makes of the text: ASS override tags, `\N` for `|`, at most 2047 bytes.
    pub ass_text: Vec<u8>,
}

/// A read MicroDVD file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrodvdSubtitles {
    /// Frames per second: the file's frame rate line, else the fallback, else 23.976.
    pub frame_rate: Rational,
    /// Time base of the frame ticks, the reciprocal of `frame_rate`.
    pub time_base: Rational,
    /// Whether one of the first three non-empty lines gave the frame rate.
    pub has_frame_rate_line: bool,
    /// The text after `{DEFAULT}{}` of the first such line among the first three non-empty lines (the stream's extradata).
    pub default_style: Option<Vec<u8>>,
    /// The events sorted by start frame (ties in file order), missing durations filled from the next start, repeated
    /// events dropped.
    pub cues: Vec<MicrodvdCue>,
}

/// C `isspace` in the "C" locale.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

/// The byte at `index`, or 0 past the end like the C string's terminator.
fn at(bytes: &[u8], index: usize) -> u8 {
    bytes.get(index).copied().unwrap_or(0)
}

/// `sscanf`'s `%d` at `pos`: optional white space, an optional sign, digits. The value is `strtol`'s (saturating) and the
/// new position is after the digits.
fn scan_int(bytes: &[u8], pos: usize) -> Option<(i64, usize)> {
    let (value, end) = strtol(bytes, pos, 10);
    // `strtol` leaves `end == pos` when nothing was converted.
    (end != pos).then_some((value, end))
}

/// `%d` stores an `int`: the low 32 bits of the `long`.
fn int_of(value: i64) -> i64 {
    i64::from(i32::from_ne_bytes(
        u32::try_from(value & 0xFFFF_FFFF).unwrap_or(0).to_ne_bytes(),
    ))
}

/// glibc `strtol`: leading white space, sign, `0x` for base 16, digits; saturates; returns the original position when
/// nothing was converted.
fn strtol(bytes: &[u8], start: usize, base: u32) -> (i64, usize) {
    let mut pos = start;
    while is_space(at(bytes, pos)) && pos < bytes.len() {
        pos = pos.saturating_add(1);
    }
    let negative = match at(bytes, pos) {
        b'-' => {
            pos = pos.saturating_add(1);
            true
        }
        b'+' => {
            pos = pos.saturating_add(1);
            false
        }
        _ => false,
    };
    let mut prefix_end = None;
    if base == 16 && at(bytes, pos) == b'0' && matches!(at(bytes, pos.saturating_add(1)), b'x' | b'X') {
        prefix_end = Some(pos.saturating_add(1));
        pos = pos.saturating_add(2);
    }
    let digits_start = pos;
    let mut value = 0_i128;
    while let Some(digit) = char::from(at(bytes, pos)).to_digit(base) {
        value = value.saturating_mul(i128::from(base)).saturating_add(i128::from(digit));
        value = value.min(i128::from(i64::MAX) + 1);
        pos = pos.saturating_add(1);
    }
    if pos == digits_start {
        // "0x" without digits converts the "0" and stops at the "x".
        return match prefix_end {
            Some(x) => (0, x),
            None => (0, start),
        };
    }
    let signed = if negative { -value } else { value };
    let clamped = signed.clamp(i128::from(i64::MIN), i128::from(i64::MAX));
    (i64::try_from(clamped).unwrap_or(0), pos)
}

/// What `sscanf(line, "{%d}{%c")` finds: the first number, and the position after the first `}`; the text needs a `{`
/// and one byte after it.
fn first_field(line: &[u8]) -> Option<(i64, usize)> {
    if at(line, 0) != b'{' {
        return None;
    }
    let (value, after) = scan_int(line, 1)?;
    if at(line, after) != b'}' {
        return None;
    }
    let after = after.saturating_add(1);
    (at(line, after) == b'{' && after.saturating_add(1) < line.len()).then_some((int_of(value), after))
}

/// `sscanf(line, "{%d}{%d}")`: both numbers. `sscanf` counts conversions, so the closing `}` need not be there.
fn both_fields(line: &[u8]) -> Option<(i64, i64)> {
    let (start, after) = first_field(line)?;
    let (end, _) = scan_int(line, after.saturating_add(1))?;
    Some((start, int_of(end)))
}

/// The three patterns of `microdvd_probe` on the data from `pos` (to the first NUL): `{%*d}{}%c`, `{%*d}{%*d}%c`,
/// `{DEFAULT}{}%c`. `%c` needs one more byte, even a line end.
fn probe_pattern(data: &[u8]) -> bool {
    if let Some(rest) = data.strip_prefix(b"{DEFAULT}{}") {
        if !rest.is_empty() {
            return true;
        }
    }
    if at(data, 0) != b'{' {
        return false;
    }
    let Some((_, after)) = scan_int(data, 1) else {
        return false;
    };
    if at(data, after) != b'}' || at(data, after.saturating_add(1)) != b'{' {
        return false;
    }
    let after = after.saturating_add(2);
    let end = if at(data, after) == b'}' {
        after
    } else {
        match scan_int(data, after) {
            Some((_, end)) if at(data, end) == b'}' => end,
            _ => return false,
        }
    };
    end.saturating_add(1) < data.len()
}

/// `ff_subtitles_next_line`: up to the first CR or LF, then all CRs, then one LF.
fn next_line_start(data: &[u8]) -> usize {
    let mut pos = data
        .iter()
        .position(|b| *b == b'\r' || *b == b'\n')
        .unwrap_or(data.len());
    while at(data, pos) == b'\r' && pos < data.len() {
        pos = pos.saturating_add(1);
    }
    if at(data, pos) == b'\n' && pos < data.len() {
        pos = pos.saturating_add(1);
    }
    pos
}

/// `microdvd_probe`: the first three lines each have the shape of an event or of the `{DEFAULT}{}` line. A file of fewer
/// than three lines is not recognised (the C probe reads past the end into the zero padding).
pub fn probe(data: &[u8]) -> bool {
    let mut data = data.split(|byte| *byte == 0).next().unwrap_or_default();
    if data.starts_with(BOM) {
        data = data.get(BOM.len()..).unwrap_or_default();
    }
    for _ in 0..3 {
        if !probe_pattern(data) {
            return false;
        }
        data = data.get(next_line_start(data)..).unwrap_or_default();
    }
    true
}

/// The line reader of the demuxer, `ff_get_line` with a 2048-byte buffer: lines end at LF, CRLF, CR or NUL, text past 2047
/// bytes is dropped; a NUL or the end of the data at the start of a line ends the reading.
struct DemuxLines<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Iterator for DemuxLines<'a> {
    /// The line's offset and its stored bytes without the line end.
    type Item = (usize, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.pos;
        let rest = self.data.get(start..)?;
        if rest.first().is_none_or(|byte| *byte == 0) {
            return None;
        }
        let content_len = rest
            .iter()
            .position(|b| matches!(*b, b'\n' | b'\r' | 0))
            .unwrap_or(rest.len());
        let mut next = start.saturating_add(content_len);
        match self.data.get(next) {
            Some(b'\r') => {
                next = next.saturating_add(1);
                if self.data.get(next) == Some(&b'\n') {
                    next = next.saturating_add(1);
                }
            }
            Some(_) => next = next.saturating_add(1),
            None => {}
        }
        self.pos = next;
        Some((start, rest.get(..content_len.min(MAX_LINE_BYTES))?))
    }
}

/// `sscanf(line, "{%d}{}%6lf")` / `"{%d}{%*d}%6lf"`: the frame number and the frame rate, when the line is a frame rate
/// line (`frame <= 1`, `3 < fps < 100`).
fn frame_rate_line(line: &[u8]) -> Result<Option<Rational>, Malformed> {
    if at(line, 0) != b'{' {
        return Ok(None);
    }
    let Some((frame, after)) = scan_int(line, 1) else {
        return Ok(None);
    };
    if at(line, after) != b'}' || at(line, after.saturating_add(1)) != b'{' {
        return Ok(None);
    }
    let after = after.saturating_add(2);
    let rate_start = if at(line, after) == b'}' {
        after.saturating_add(1)
    } else {
        match scan_int(line, after) {
            Some((_, end)) if at(line, end) == b'}' => end.saturating_add(1),
            _ => return Ok(None),
        }
    };
    if int_of(frame) > 1 {
        return Ok(None);
    }
    let mut start = rate_start;
    while is_space(at(line, start)) && start < line.len() {
        start = start.saturating_add(1);
    }
    let token = line
        .get(start..)
        .unwrap_or_default()
        .get(..FRAME_RATE_TOKEN_BYTES)
        .or_else(|| line.get(start..))
        .unwrap_or_default();
    parse_frame_rate(token)
}

/// `strtod` on at most six bytes, then `fps > 3 && fps < 100` and `av_d2q(fps, 100000)`. A decimal of at most six
/// characters has a denominator below 100000, so the reduced fraction is what `av_d2q` returns.
fn parse_frame_rate(token: &[u8]) -> Result<Option<Rational>, Malformed> {
    let mut pos = 0;
    let negative = match at(token, 0) {
        b'-' => {
            pos = 1;
            true
        }
        b'+' => {
            pos = 1;
            false
        }
        _ => false,
    };
    if at(token, pos) == b'0' && matches!(at(token, pos.saturating_add(1)), b'x' | b'X') {
        return Err(Malformed::new(0, "hexadecimal MicroDVD frame rate is not modelled"));
    }
    let mut mantissa = 0_u64;
    let mut fraction_digits = 0_u32;
    let mut seen_dot = false;
    let mut digits = 0_u32;
    while pos < token.len() {
        let byte = at(token, pos);
        if byte.is_ascii_digit() {
            mantissa = mantissa
                .saturating_mul(10)
                .saturating_add(u64::from(byte.saturating_sub(b'0')));
            digits += 1;
            if seen_dot {
                fraction_digits += 1;
            }
        } else if byte == b'.' && !seen_dot {
            seen_dot = true;
        } else {
            break;
        }
        pos = pos.saturating_add(1);
    }
    if digits == 0 || negative {
        return Ok(None);
    }
    let mut exponent = 0_i32;
    if matches!(at(token, pos), b'e' | b'E') {
        let mut cursor = pos.saturating_add(1);
        let exponent_negative = match at(token, cursor) {
            b'-' => {
                cursor = cursor.saturating_add(1);
                true
            }
            b'+' => {
                cursor = cursor.saturating_add(1);
                false
            }
            _ => false,
        };
        let digits_start = cursor;
        let mut value = 0_i32;
        while cursor < token.len() && at(token, cursor).is_ascii_digit() {
            value = value
                .saturating_mul(10)
                .saturating_add(i32::from(at(token, cursor).saturating_sub(b'0')));
            cursor = cursor.saturating_add(1);
        }
        if cursor > digits_start {
            exponent = if exponent_negative { -value } else { value };
        }
    }
    // The value is mantissa * 10^(exponent - fraction_digits); six characters keep every term tiny.
    let scale = exponent.saturating_sub(i32::try_from(fraction_digits).unwrap_or(0));
    let (mut num, mut den) = (u128::from(mantissa), 1_u128);
    let power = 10_u128.checked_pow(scale.unsigned_abs().min(30)).unwrap_or(1);
    if scale >= 0 {
        num = num.saturating_mul(power);
    } else {
        den = power;
    }
    if num <= den.saturating_mul(3) || num >= den.saturating_mul(100) {
        return Ok(None);
    }
    let divisor = gcd(num, den);
    let reduced = (
        u64::try_from(num / divisor).unwrap_or(0),
        u64::try_from(den / divisor).unwrap_or(1),
    );
    Ok(Some(Rational {
        num: reduced.0,
        den: reduced.1,
    }))
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// One event of the file before sorting.
struct RawEvent<'a> {
    start: i64,
    duration: i64,
    text: &'a [u8],
}

/// The event part of `microdvd_read_header`: skip two `}`, the text must be non-empty, and `{%d}{%c` must read.
fn parse_event(line: &[u8]) -> Option<RawEvent<'_>> {
    let first = line.iter().position(|b| *b == b'}')?.saturating_add(1);
    let second = line
        .get(first..)?
        .iter()
        .position(|b| *b == b'}')?
        .saturating_add(first)
        .saturating_add(1);
    let text = line.get(second..).filter(|text| !text.is_empty())?;
    let (start, _) = first_field(line)?;
    let duration = both_fields(line).map_or(-1, |(start, end)| end - start);
    Some(RawEvent { start, duration, text })
}

/// Parses a MicroDVD file with the default frame rate fallback.
///
/// # Errors
///
/// [`Malformed`] for a file above the size limit, more events than the cue limit, or a shape this port does not model.
pub fn parse(data: &[u8]) -> Result<MicrodvdSubtitles, Malformed> {
    parse_with_fallback(data, None)
}

/// Parses a file with the demuxer's `subfps` option (`None` for the option's default, unset).
///
/// # Errors
///
/// As [`parse`]; also a fallback with a zero denominator.
pub fn parse_with_fallback(data: &[u8], fallback: Option<Rational>) -> Result<MicrodvdSubtitles, Malformed> {
    if data.len() as u64 > crate::limits::MAX_PROBE_MEMORY_PER_FILE {
        return Err(Malformed::new(0, "subtitle file larger than the limit"));
    }
    if fallback.is_some_and(|rate| rate.den == 0) {
        return Err(Malformed::new(
            0,
            "MicroDVD fallback frame rate with a zero denominator",
        ));
    }
    let mut frame_rate = DEFAULT_FRAME_RATE;
    let mut has_frame_rate_line = false;
    let mut default_style: Option<Vec<u8>> = None;
    let mut seen = 0_u32;
    let mut events: Vec<RawEvent<'_>> = Vec::new();

    for (offset, raw) in (DemuxLines { data, pos: 0 }) {
        let line = raw.strip_prefix(BOM).unwrap_or(raw);
        let line = line
            .get(
                ..line
                    .iter()
                    .position(|b| *b == b'\r' || *b == b'\n')
                    .unwrap_or(line.len()),
            )
            .unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let in_header = seen < 3;
        seen = seen.saturating_add(1);
        if in_header {
            if let Some(rate) = frame_rate_line(line)? {
                frame_rate = rate;
                has_frame_rate_line = true;
                continue;
            }
            if default_style.is_none() {
                if let Some(style) = line.strip_prefix(b"{DEFAULT}{}").filter(|style| !style.is_empty()) {
                    default_style = Some(style.to_vec());
                    continue;
                }
            }
        }
        if let Some(event) = parse_event(line) {
            if events.len() >= crate::limits::MAX_SUBTITLE_CUES {
                return Err(Malformed::new(offset as u64, "more MicroDVD events than the limit"));
            }
            events.push(event);
        }
    }

    // `ff_subtitles_queue_finalize`: sort by start (ties keep file order), fill missing durations, drop repeats.
    events.sort_by_key(|event| event.start);
    for index in 0..events.len().saturating_sub(1) {
        let next_start = events.get(index.saturating_add(1)).map(|event| event.start);
        if let (Some(next_start), Some(event)) = (next_start, events.get_mut(index)) {
            if event.duration < 0 && next_start >= event.start {
                event.duration = next_start - event.start;
            }
        }
    }
    let mut kept: Vec<RawEvent<'_>> = Vec::with_capacity(events.len());
    for event in events {
        let repeat = kept.last().is_some_and(|last| {
            last.start == event.start && last.duration == event.duration && last.text == event.text
        });
        if !repeat {
            kept.push(event);
        }
    }

    let frame_rate = if has_frame_rate_line {
        frame_rate
    } else {
        fallback.filter(|rate| rate.num > 0).unwrap_or(DEFAULT_FRAME_RATE)
    };
    let cues = kept
        .iter()
        .map(|event| MicrodvdCue {
            start_frame: event.start,
            duration_frames: event.duration,
            ass_text: microdvd_to_ass(event.text),
        })
        .collect();
    Ok(MicrodvdSubtitles {
        frame_rate,
        time_base: Rational {
            num: frame_rate.den,
            den: frame_rate.num,
        },
        has_frame_rate_line,
        default_style,
        cues,
    })
}

const PERSISTENT_OFF: u8 = 0;
const PERSISTENT_ON: u8 = 1;
const PERSISTENT_OPENED: u8 = 2;

/// `struct microdvd_tag`: `key` 0 means unset.
#[derive(Debug, Clone, Default)]
struct Tag {
    key: u8,
    persistent: u8,
    data1: u32,
    data2: u32,
    string: Vec<u8>,
}

fn tag_slot(key: u8) -> Option<usize> {
    TAG_KEYS.iter().position(|candidate| *candidate == key)
}

/// `check_for_italic_slash_marker`: a leading `/` is a non-persistent italic.
fn italic_slash(tags: &mut [Tag; TAG_COUNT], text: &[u8], pos: usize) -> usize {
    if at(text, pos) != b'/' || pos >= text.len() {
        return pos;
    }
    if let Some(tag) = tag_slot(b'y').and_then(|slot| tags.get_mut(slot)) {
        tag.key = b'y';
        tag.data1 |= 1;
    }
    pos.saturating_add(1)
}

/// The bytes from `pos` up to the first `}`, with the position of that `}`.
fn until_brace(text: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    let rest = text.get(pos..)?;
    let len = rest.iter().position(|b| *b == b'}')?;
    Some((rest.get(..len)?, pos.saturating_add(len)))
}

fn low32(value: i64) -> u32 {
    u32::try_from(value & 0xFFFF_FFFF).unwrap_or(0)
}

/// `microdvd_load_tags`: reads the tags and the italic marker at `pos`, returns the position of the text.
fn load_tags(tags: &mut [Tag; TAG_COUNT], text: &[u8], pos: usize) -> usize {
    let mut s = italic_slash(tags, text, pos);
    while at(text, s) == b'{' && s < text.len() {
        let start = s;
        let tag_char = at(text, s.saturating_add(1));
        if tag_char == 0 || at(text, s.saturating_add(2)) != b':' {
            break;
        }
        s = s.saturating_add(3);
        let mut tag = Tag::default();
        match tag_char {
            b'Y' | b'y' => {
                if tag_char == b'Y' {
                    tag.persistent = PERSISTENT_ON;
                }
                while at(text, s) != 0 && at(text, s) != b'}' && s.saturating_sub(start) < MAX_STYLE_TAG_SPAN {
                    if let Some(index) = STYLE_KEYS.iter().position(|style| *style == at(text, s)) {
                        tag.data1 |= 1_u32 << index;
                    }
                    s = s.saturating_add(1);
                }
                if at(text, s) == b'}' {
                    tag.key = tag_char;
                }
            }
            b'C' | b'c' => {
                if tag_char == b'C' {
                    tag.persistent = PERSISTENT_ON;
                }
                while matches!(at(text, s), b'$' | b'#') {
                    s = s.saturating_add(1);
                }
                let (value, end) = strtol(text, s, 16);
                s = end;
                tag.data1 = low32(value & 0x00FF_FFFF);
                if at(text, s) == b'}' {
                    tag.key = b'c';
                }
            }
            b'F' | b'f' | b'H' => {
                if tag_char == b'F' {
                    tag.persistent = PERSISTENT_ON;
                }
                if let Some((string, close)) = until_brace(text, s) {
                    tag.string = string.to_vec();
                    s = close;
                    tag.key = if tag_char == b'H' { b'h' } else { b'f' };
                }
            }
            b'S' | b's' => {
                if tag_char == b'S' {
                    tag.persistent = PERSISTENT_ON;
                }
                let (value, end) = strtol(text, s, 10);
                s = end;
                tag.data1 = low32(value);
                if at(text, s) == b'}' {
                    tag.key = b's';
                }
            }
            b'P' => {
                if at(text, s) != 0 {
                    tag.persistent = PERSISTENT_ON;
                    tag.data1 = u32::from(at(text, s) == b'1');
                    s = s.saturating_add(1);
                    if at(text, s) == b'}' {
                        tag.key = b'p';
                    }
                }
            }
            b'o' => {
                tag.persistent = PERSISTENT_ON;
                let (x, end) = strtol(text, s, 10);
                s = end;
                tag.data1 = low32(x);
                if at(text, s) == b',' {
                    s = s.saturating_add(1);
                    let (y, end) = strtol(text, s, 10);
                    s = end;
                    tag.data2 = low32(y);
                    if at(text, s) == b'}' {
                        tag.key = b'o';
                    }
                }
            }
            // An unknown tag is text.
            _ => {}
        }
        if tag.key == 0 {
            return start;
        }
        if let Some(slot) = tag_slot(tag.key).and_then(|slot| tags.get_mut(slot)) {
            *slot = tag;
        }
        s = s.saturating_add(1);
    }
    italic_slash(tags, text, s)
}

fn signed(value: u32) -> i32 {
    i32::from_ne_bytes(value.to_ne_bytes())
}

/// `microdvd_open_tags`.
fn open_tags(out: &mut Vec<u8>, tags: &mut [Tag; TAG_COUNT]) {
    for tag in tags.iter_mut() {
        if tag.persistent == PERSISTENT_OPENED {
            continue;
        }
        match tag.key {
            b'Y' | b'y' => {
                for (index, style) in STYLE_KEYS.iter().enumerate() {
                    if tag.data1 & (1_u32 << index) != 0 {
                        out.extend_from_slice(format!("{{\\{}1}}", char::from(*style)).as_bytes());
                    }
                }
            }
            b'c' => out.extend_from_slice(format!("{{\\c&H{:06X}&}}", tag.data1).as_bytes()),
            b'f' => {
                out.extend_from_slice(b"{\\fn");
                out.extend_from_slice(&tag.string);
                out.push(b'}');
            }
            b's' => out.extend_from_slice(format!("{{\\fs{}}}", signed(tag.data1)).as_bytes()),
            b'p' if tag.data1 == 0 => out.extend_from_slice(b"{\\an8}"),
            b'o' => out.extend_from_slice(format!("{{\\pos({},{})}}", signed(tag.data1), signed(tag.data2)).as_bytes()),
            _ => {}
        }
        if tag.persistent == PERSISTENT_ON {
            tag.persistent = PERSISTENT_OPENED;
        }
    }
}

/// `microdvd_close_no_persistent_tags`.
fn close_non_persistent(out: &mut Vec<u8>, tags: &mut [Tag; TAG_COUNT]) {
    for tag in tags.iter_mut().rev() {
        if tag.persistent != PERSISTENT_OFF {
            continue;
        }
        match tag.key {
            b'y' => {
                for (index, style) in STYLE_KEYS.iter().enumerate().rev() {
                    if tag.data1 & (1_u32 << index) != 0 {
                        out.extend_from_slice(format!("{{\\{}0}}", char::from(*style)).as_bytes());
                    }
                }
            }
            b'c' => out.extend_from_slice(b"{\\c}"),
            b'f' => out.extend_from_slice(b"{\\fn}"),
            b's' => out.extend_from_slice(b"{\\fs}"),
            _ => {}
        }
        tag.key = 0;
    }
}

/// `microdvd_decode_frame`: the ASS text of one event's text (cut at the first NUL, at most 2047 bytes).
fn microdvd_to_ass(text: &[u8]) -> Vec<u8> {
    let text = text.split(|byte| *byte == 0).next().unwrap_or_default();
    let mut tags: [Tag; TAG_COUNT] = std::array::from_fn(|_| Tag::default());
    let mut out = Vec::with_capacity(text.len().saturating_add(32));
    let mut pos = 0;
    while pos < text.len() {
        pos = load_tags(&mut tags, text, pos);
        open_tags(&mut out, &mut tags);
        let rest = text.get(pos..).unwrap_or_default();
        let len = rest.iter().position(|b| *b == b'|').unwrap_or(rest.len());
        out.extend_from_slice(rest.get(..len).unwrap_or_default());
        pos = pos.saturating_add(len);
        if at(text, pos) == b'|' && pos < text.len() {
            close_non_persistent(&mut out, &mut tags);
            out.extend_from_slice(b"\\N");
            pos = pos.saturating_add(1);
        }
    }
    out.truncate(MAX_ASS_TEXT_BYTES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ass(text: &[u8]) -> String {
        String::from_utf8_lossy(&microdvd_to_ass(text)).into_owned()
    }

    #[test]
    fn probe_needs_three_event_shaped_lines_and_a_byte_after_each_prefix() {
        assert!(probe(b"{1}{2}a\n{3}{}b\n{DEFAULT}{}c\n"));
        assert!(probe(b"\xEF\xBB\xBF{1}{2}a\r\n{3}{4}b\r\n{5}{6}c"));
        // `%c` takes the line end as its byte.
        assert!(probe(b"{1}{2}\n{3}{4}\n{5}{6}\n"));
        assert!(!probe(b"{1}{2}a\n{3}{4}b\n"));
        assert!(!probe(b"{1}{2}a\n\n{5}{6}c\n"));
        assert!(!probe(b"{1}{2}a\n{3}{4}b\n{x}{6}c\n"));
    }

    #[test]
    fn frame_rate_line_default_style_and_events_are_read() {
        let parsed = parse(b"{1}{1}25\n{DEFAULT}{}{Y:b}\n{0}{24}Hello|World\n").expect("readable");
        assert_eq!(parsed.frame_rate, Rational { num: 25, den: 1 });
        assert_eq!(parsed.time_base, Rational { num: 1, den: 25 });
        assert!(parsed.has_frame_rate_line);
        assert_eq!(parsed.default_style.as_deref(), Some(&b"{Y:b}"[..]));
        let cue = parsed.cues.first().expect("one event");
        assert_eq!((cue.start_frame, cue.duration_frames), (0, 24));
        assert_eq!(cue.ass_text, b"Hello\\NWorld");
    }

    #[test]
    fn a_missing_end_frame_takes_the_next_start_and_the_last_stays_open() {
        let parsed = parse(b"{10}{}a\n{50}{}b\n{90}{}c\n").expect("readable");
        let durations: Vec<i64> = parsed.cues.iter().map(|c| c.duration_frames).collect();
        assert_eq!(durations, [40, 40, -1]);
        assert_eq!(parsed.frame_rate, DEFAULT_FRAME_RATE);
        assert!(!parsed.has_frame_rate_line);
    }

    #[test]
    fn repeated_events_are_dropped_and_starts_are_sorted() {
        let parsed = parse(b"{50}{60}B\n{0}{24}A\n{0}{24}A\n").expect("readable");
        let starts: Vec<i64> = parsed.cues.iter().map(|c| c.start_frame).collect();
        assert_eq!(starts, [0, 50]);
    }

    #[test]
    fn style_colour_font_size_and_position_tags_become_ass_overrides() {
        assert_eq!(
            ass(b"{Y:bi}{c:$ff0000}{F:Arial}{S:28}{P:0}{o:12,34}Hello|World"),
            r"{\c&HFF0000&}{\fnArial}{\fs28}{\i1}{\b1}{\an8}{\pos(12,34)}Hello{\c}\NWorld"
        );
        assert_eq!(ass(b"/Slanted|plain"), r"{\i1}Slanted{\i0}\Nplain");
        assert_eq!(ass(b"{y:b}Bold|Next"), r"{\b1}Bold{\b0}\NNext");
    }

    #[test]
    fn unknown_or_broken_tags_stay_text() {
        assert_eq!(ass(b"{Z:1}stay"), "{Z:1}stay");
        assert_eq!(ass(b"{c:zz}x"), "{c:zz}x");
        assert_eq!(ass(b"{y:b"), "{y:b");
    }

    #[test]
    fn long_lines_are_cut_at_2047_bytes_and_the_ass_text_too() {
        let mut data = b"{0}{24}".to_vec();
        data.extend(std::iter::repeat_n(b'x', 3000));
        data.push(b'\n');
        let parsed = parse(&data).expect("readable");
        assert_eq!(parsed.cues.first().map(|c| c.ass_text.len()), Some(MAX_LINE_BYTES - 7));
    }

    #[test]
    fn a_hexadecimal_frame_rate_and_a_zero_denominator_fallback_are_refused() {
        assert!(parse(b"{1}{1}0x19\n").is_err());
        assert!(parse_with_fallback(b"{0}{1}x\n", Some(Rational { num: 24, den: 0 })).is_err());
    }

    #[test]
    fn the_fallback_applies_only_without_a_frame_rate_line() {
        let fallback = Some(Rational { num: 24, den: 1 });
        assert_eq!(
            parse_with_fallback(b"{0}{1}x\n", fallback).map(|p| p.frame_rate).ok(),
            Some(Rational { num: 24, den: 1 })
        );
        assert_eq!(
            parse_with_fallback(b"{1}{1}30\n{0}{1}x\n", fallback)
                .map(|p| p.frame_rate)
                .ok(),
            Some(Rational { num: 30, den: 1 })
        );
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = probe(&data);
            let _ = parse(&data);
        }

        #[test]
        fn tag_soup_never_panics_and_stays_bounded(text in "[{}:|/$#,a-zA-Z0-9 .-]{0,600}") {
            let out = microdvd_to_ass(text.as_bytes());
            prop_assert!(out.len() <= MAX_ASS_TEXT_BYTES);
        }
    }
}
