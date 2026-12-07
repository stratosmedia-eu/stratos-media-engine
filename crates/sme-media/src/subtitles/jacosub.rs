// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: ported to Rust as a JACOsub reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/jacosubdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/jacosubdec.c @ 1041abdc962f

//! JACOsub subtitles: what `jacosub_read_header` and `read_ts` (libavformat/jacosubdec.c) make of a file, and the
//! ASS text that `jacosub_to_ass` (libavcodec/jacosubdec.c) makes of each cue. A timed line is `H:M:S.F H:M:S.F text` or
//! `@START @END text` (frames at `#TIMERES`, 30 by default); the text is what follows the second blank of the line. A line
//! ending in `\` (before the newline) continues in the next line. `#SHIFT` (the first one) and `#TIMERES` move the times, and
//! the times are centiseconds. The first word of a text that starts with a letter is a directive: `{\anN}` for an alignment
//! (`VB`/`VM`/`VT`, `JL`/`JC`/`JR`), and the word itself is dropped (the reference does so).
//!
//! The cue text is the ASS text (as `-c:s ass` gives it), so an event with an empty text is still a cue.

use super::{Line, Lines, MAX_SUBTITLE_CUES, Subtitles, Timed, finish_timed, probe, text_of};
use crate::malformed::Malformed;

/// Frames per second when `#TIMERES` is missing or invalid.
const DEFAULT_TIMERES: u32 = 30;

/// The longest line the reference keeps: its line buffer is 512 bytes, one of them the terminator.
const MAX_LINE_BYTES: usize = 511;

/// Longest directive word kept (the reference's buffer of 128 bytes, one of them the terminator).
const MAX_DIRECTIVE_BYTES: usize = 127;

/// Milliseconds per centisecond, the reference's time base.
const MS_PER_CENTISECOND: u64 = 10;

/// A number from the file that does not fit the type the reference reads it into (or the 64-bit arithmetic of its times).
/// The reference would wrap it; sme drops the cue (or the directive) with a warning instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OutOfRange;

/// The reference's `jss_whitespace`: a space, or a byte from tab to carriage return.
fn is_blank(byte: u8) -> bool {
    byte == b' ' || (b'\t'..=b'\r').contains(&byte)
}

/// Skips the reference's whitespace at the start of `bytes`.
fn skip_blanks(bytes: &[u8]) -> &[u8] {
    let count = bytes.iter().take_while(|&&b| is_blank(b)).count();
    bytes.get(count..).unwrap_or_default()
}

/// Reads one number as `sscanf` does: blanks skipped, an optional sign, at least one digit. `Err` when the digits do not fit
/// an `i128`; the rest of the bytes after the digits is returned with the value.
fn scan_number(bytes: &[u8]) -> Option<(Result<i128, OutOfRange>, &[u8])> {
    let rest = skip_blanks(bytes);
    let (negative, digits_at) = match rest.first() {
        Some(b'-') => (true, 1),
        Some(b'+') => (false, 1),
        _ => (false, 0),
    };
    let (digits, after) = rest
        .get(digits_at..)?
        .split_at_checked(rest.get(digits_at..)?.iter().take_while(|b| b.is_ascii_digit()).count())?;
    if digits.is_empty() {
        return None;
    }
    let value = digits
        .iter()
        .try_fold(0i128, |acc, &d| acc.checked_mul(10)?.checked_add(i128::from(d - b'0')))
        .and_then(|v| if negative { v.checked_neg() } else { Some(v) })
        .ok_or(OutOfRange);
    Some((value, after))
}

/// A `%u` read from the file: its value, or [`OutOfRange`].
type Unsigned = Result<u32, OutOfRange>;

/// One `%u` of the reference: a value that fits 32 bits (a negative one does not).
fn scan_unsigned(bytes: &[u8]) -> Option<(Result<u32, OutOfRange>, &[u8])> {
    let (value, rest) = scan_number(bytes)?;
    Some((value.and_then(|v| u32::try_from(v).map_err(|_| OutOfRange)), rest))
}

/// One `%d` of the reference: a value that fits a C `int`.
fn scan_int(bytes: &[u8]) -> Option<(Result<i32, OutOfRange>, &[u8])> {
    let (value, rest) = scan_number(bytes)?;
    Some((value.and_then(|v| i32::try_from(v).map_err(|_| OutOfRange)), rest))
}

/// Consumes one literal byte, if it is there.
fn literal(bytes: &[u8], expected: u8) -> Option<&[u8]> {
    (bytes.first() == Some(&expected)).then(|| bytes.get(1..).unwrap_or_default())
}

/// The timed form `H:M:S.F H:M:S.F` (eight values, the separators as the reference's format), then the rest after blanks.
/// A value that does not fit is `Err` in its place (the line is still timed, and the cue is dropped with a warning).
fn timed_values(bytes: &[u8]) -> Option<([Unsigned; 8], &[u8])> {
    let mut values: [Unsigned; 8] = [Ok(0); 8];
    let mut rest = bytes;
    for (group, base) in [0usize, 4].into_iter().enumerate() {
        for (index, separator) in b"::.".iter().copied().enumerate() {
            let (value, after) = scan_unsigned(rest)?;
            if let Some(slot) = values.get_mut(base + index) {
                *slot = value;
            }
            rest = literal(after, separator)?;
        }
        let (value, after) = scan_unsigned(rest)?;
        if let Some(slot) = values.get_mut(base + 3) {
            *slot = value;
        }
        rest = after;
        if group == 0 {
            // the blank between the two times (zero or more blanks, as the format's space)
            rest = skip_blanks(rest);
        }
    }
    Some((values, skip_blanks(rest)))
}

/// Whether a line is a timed line (`timed_line` of the reference, on the line without its leading blanks).
fn is_timed(line: &[u8]) -> bool {
    if let Some((_, rest)) = timed_values(line) {
        return !rest.is_empty();
    }
    match at_form(line) {
        Some((start, end, rest)) => {
            // a frame range that is backwards is not a timed line; one out of range is timed (and dropped later)
            !rest.is_empty() && !matches!((start, end), (Ok(s), Ok(e)) if s >= e)
        }
        None => false,
    }
}

/// The frame form `@START @END` as `sscanf("@%u @%u %c")` reads it: the frames and what follows.
fn at_form(line: &[u8]) -> Option<(Unsigned, Unsigned, &[u8])> {
    let rest = literal(line, b'@')?;
    let (start, rest) = scan_unsigned(rest)?;
    let rest = literal(skip_blanks(rest), b'@')?;
    let (end, rest) = scan_unsigned(rest)?;
    Some((start, end, skip_blanks(rest)))
}

/// `timed_line` (`libavformat/jacosubdec.c:43-49`) using C `sscanf` whitespace, `%u`, `%c`, and signed `int` checks.
fn c_timed_line(bytes: &[u8]) -> bool {
    fn hmsf(input: &[u8]) -> Option<&[u8]> {
        let (_, r) = probe::scan_c_uint(input, None)?;
        let r = r.strip_prefix(b":")?;
        let (_, r) = probe::scan_c_uint(r, None)?;
        let r = r.strip_prefix(b":")?;
        let (_, r) = probe::scan_c_uint(r, None)?;
        let r = r.strip_prefix(b".")?;
        probe::scan_c_uint(r, None).map(|(_, tail)| tail)
    }
    if let Some(r) = hmsf(bytes)
        && let Some(r) = hmsf(probe::skip_c_space(r))
        && !probe::skip_c_space(r).is_empty()
    {
        return true;
    }
    let to_c_int = |v: u64| {
        let low = u32::try_from(v & u64::from(u32::MAX)).unwrap_or(u32::MAX);
        i32::from_ne_bytes(low.to_ne_bytes())
    };
    if let Some(r) = bytes.strip_prefix(b"@")
        && let Some((fs, r)) = probe::scan_c_uint(r, None)
        && let Some(r) = probe::skip_c_space(r).strip_prefix(b"@")
        && let Some((fe, r)) = probe::scan_c_uint(r, None)
        && !probe::skip_c_space(r).is_empty()
    {
        return to_c_int(fs) < to_c_int(fe);
    }
    false
}

/// `jacosub_probe` (`libavformat/jacosubdec.c:51-70`) score (`AVPROBE_SCORE_EXTENSION + 1 = 51` or `0`).
#[must_use]
pub fn probe_score(data: &[u8]) -> u8 {
    let mut s = probe::c_str(data);
    s = s.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(s);
    while !s.is_empty() {
        s = skip_blanks(s);
        if s.is_empty() {
            break;
        }
        if !matches!(s.first(), Some(b'#' | b'\n')) {
            return if c_timed_line(s) {
                probe::AVPROBE_SCORE_EXTENSION + 1
            } else {
                0
            };
        }
        let next = probe::next_line_start(s);
        if next == 0 {
            break;
        }
        s = s.get(next..).unwrap_or_default();
    }
    0
}

/// One frame count of the timed form: `(H*3600 + M*60 + S) * timeres + F`, which must fit a C `int`.
fn timed_frames(h: u32, m: u32, s: u32, f: u32, timeres: u32) -> Result<i64, OutOfRange> {
    let seconds = i128::from(h)
        .checked_mul(3600)
        .and_then(|v| v.checked_add(i128::from(m).checked_mul(60)?))
        .and_then(|v| v.checked_add(i128::from(s)))
        .ok_or(OutOfRange)?;
    let frames = seconds
        .checked_mul(i128::from(timeres))
        .and_then(|v| v.checked_add(i128::from(f)))
        .ok_or(OutOfRange)?;
    i32::try_from(frames).map(i64::from).map_err(|_| OutOfRange)
}

/// Start and duration in centiseconds of a packet, as `read_ts` gives them with the file's shift and frame rate. `Ok(None)`
/// when the packet has no timing (the reference then keeps a zero start and duration).
fn read_ts(packet: &[u8], shift: i64, timeres: u32) -> Result<Option<(i64, i64)>, OutOfRange> {
    let (start, end) = if let Some((values, _)) = timed_values(packet) {
        let [h1, m1, s1, f1, h2, m2, s2, f2] = values;
        (
            timed_frames(h1?, m1?, s1?, f1?, timeres)?,
            timed_frames(h2?, m2?, s2?, f2?, timeres)?,
        )
    } else if let Some((start, end, _)) = at_form(packet) {
        let frame = |value: Result<u32, OutOfRange>| value.and_then(|v| i32::try_from(v).map_err(|_| OutOfRange));
        (i64::from(frame(start)?), i64::from(frame(end)?))
    } else {
        return Ok(None);
    };
    // centiseconds: (frames + shift) * 100 / timeres, the timeres being at least 1
    let scale = |frames: i64| {
        frames
            .checked_add(shift)
            .and_then(|v| v.checked_mul(100))
            .map(|v| v / i64::from(timeres))
            .ok_or(OutOfRange)
    };
    let (start, end) = (scale(start)?, scale(end)?);
    let duration = end.checked_sub(start).ok_or(OutOfRange)?;
    Ok(Some((start, duration)))
}

/// The shift of `#SHIFT` as `get_shift` reads it, in frames: `[H:][M:]S[.F]` with one or two separators. A single number
/// is no shift, as the reference clears it. `Err` when a number does not fit, or the shift does not fit a C `int`.
fn get_shift(timeres: u32, bytes: &[u8]) -> Result<i64, OutOfRange> {
    let mut parts = [0i32; 4];
    let mut count = 0;
    let mut rest = bytes;
    while count < 4 {
        let Some((value, after)) = scan_int(rest) else {
            break;
        };
        if let Some(slot) = parts.get_mut(count) {
            *slot = value?;
        }
        count += 1;
        match after.first() {
            Some(b':') | Some(b'.') if count < 4 => rest = after.get(1..).unwrap_or_default(),
            _ => break,
        }
    }
    let [first, second, third, fourth] = parts;
    let negative = bytes.first() == Some(&b'-') || first < 0;
    // only the first value loses its sign (`h = FFABS(h)`); the others keep theirs
    let first = i64::from(first).checked_abs().ok_or(OutOfRange)?;
    let [mut hours, mut minutes, mut seconds, mut fraction] =
        [first, i64::from(second), i64::from(third), i64::from(fourth)];
    // one value: cleared; two: seconds and fraction; three: minutes, seconds, fraction (the reference's fall-through)
    match count {
        1 => (hours, minutes, seconds, fraction) = (0, 0, 0, 0),
        2 => (hours, minutes, seconds, fraction) = (0, 0, first, i64::from(second)),
        3 => (hours, minutes, seconds, fraction) = (0, first, i64::from(second), i64::from(third)),
        _ => {}
    }
    let whole = hours
        .checked_mul(3600)
        .and_then(|v| v.checked_add(minutes.checked_mul(60)?))
        .and_then(|v| v.checked_add(seconds))
        .ok_or(OutOfRange)?;
    let timeres = i64::from(timeres);
    let limit = i64::MAX
        .checked_sub(fraction.checked_abs().ok_or(OutOfRange)?)
        .ok_or(OutOfRange)?
        / timeres;
    if whole.checked_abs().ok_or(OutOfRange)? > limit {
        return Err(OutOfRange);
    }
    let ticks = whole
        .checked_mul(timeres)
        .and_then(|v| v.checked_add(fraction))
        .ok_or(OutOfRange)?;
    let value = if negative {
        ticks.checked_neg().ok_or(OutOfRange)?
    } else {
        ticks
    };
    i32::try_from(value).map(i64::from).map_err(|_| OutOfRange)
}

/// `#TIMERES` as `strtol` reads it: an invalid value (zero, negative, above 32 bits, or too long) gives the default.
fn timeres_of(bytes: &[u8]) -> u32 {
    match scan_number(bytes) {
        Some((Ok(value), _)) => u32::try_from(value).ok().filter(|&v| v > 0).unwrap_or(DEFAULT_TIMERES),
        _ => DEFAULT_TIMERES,
    }
}

/// The directives that become `{\anN}`: the first of each group wins, as the reference's `strstr` order.
fn alignment(directives: &[u8]) -> Option<u8> {
    let has = |word: &[u8]| directives.windows(2).any(|w| w == word);
    let vertical = if has(b"VB") {
        1
    } else if has(b"VM") {
        2
    } else if has(b"VT") {
        3
    } else {
        0
    };
    let horizontal = if has(b"JC") {
        2
    } else if has(b"JL") {
        1
    } else if has(b"JR") {
        3
    } else {
        0
    };
    if vertical == 0 && horizontal == 0 {
        return None;
    }
    // `VB` bottom, `VM` middle, `VT` top; `JC` centre, `JL` left, `JR` right; the default is bottom centre
    let vertical = if vertical == 0 { 1 } else { vertical };
    let horizontal = if horizontal == 0 { 2 } else { horizontal };
    Some(match (vertical, horizontal) {
        (1, 1) => 1,
        (1, 2) => 2,
        (1, 3) => 3,
        (2, 1) => 4,
        (2, 2) => 5,
        (2, 3) => 6,
        (3, 1) => 7,
        (3, 2) => 8,
        _ => 9,
    })
}

/// The ASS text of a JACOsub text (`jacosub_to_ass`), returning `false` in the second element when an escape depends on
/// runtime clock (`\D`/`\T`), skips raw bytes (`\C`/`\F`), or exceeds the reference's `JSS_MAX_LINESIZE` buffer.
fn ass_text_checked(text: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut exact = true;
    let mut src = text;
    let mut directives = Vec::new();
    if src.first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'[') {
        // the first word, up to a blank, is a directive (upper case, at most 127 bytes), and it is not text
        let word = src
            .iter()
            .take(MAX_DIRECTIVE_BYTES)
            .take_while(|&&b| !is_blank(b))
            .count();
        directives = src.get(..word).unwrap_or_default().to_ascii_uppercase();
        src = skip_blanks(src.get(word..).unwrap_or_default());
    }
    if let Some(an) = alignment(&directives) {
        out.extend_from_slice(format!("{{\\an{an}}}").as_bytes());
    }
    while let Some(&first) = src.first() {
        if first == b'\n' {
            break;
        }
        if first == b'\r' {
            // the carriage return of a CRLF line is not in the reference's ASS text
            exact = false;
            src = src.get(1..).unwrap_or_default();
            continue;
        }
        if first == b'\\' && src.get(1) == Some(&b'\n') {
            // the text goes on in the next line
            src = skip_blanks(src.get(2..).unwrap_or_default());
            continue;
        }
        match ESCAPES.iter().find(|(from, _)| src.starts_with(from)) {
            Some((from, arg)) => {
                src = src.get(from.len()..).unwrap_or_default();
                match arg {
                    Escape::Text(text) => out.extend_from_slice(text),
                    // a colour or font id: the id is skipped, nothing is written (and could cross `\n` / EOF in C)
                    Escape::Skip => {
                        exact = false;
                        src = src.get(1..).unwrap_or_default();
                    }
                    // the date and time depend on the clock: not compared, nothing is written
                    Escape::Clock => exact = false,
                }
            }
            None => {
                out.push(first);
                src = src.get(1..).unwrap_or_default();
            }
        }
    }
    if out.len() > MAX_LINE_BYTES {
        exact = false;
    }
    (out, exact)
}

/// What an escape becomes in the ASS text.
enum Escape {
    /// Written as is.
    Text(&'static [u8]),
    /// Written as nothing, and the byte after it skipped (colour and font ids).
    Skip,
    /// The current date or time (not reproducible).
    Clock,
}

/// The escapes of `ass_codes_map`, in the reference's order (the first match wins).
const ESCAPES: [(&[u8], Escape); 14] = [
    (b"\\~", Escape::Text(b"~")),
    (b"~", Escape::Text(b"{\\h}")),
    (b"\\n", Escape::Text(b"\\N")),
    (b"\\D", Escape::Clock),
    (b"\\T", Escape::Clock),
    (b"\\N", Escape::Text(b"{\\r}")),
    (b"\\I", Escape::Text(b"{\\i1}")),
    (b"\\i", Escape::Text(b"{\\i0}")),
    (b"\\B", Escape::Text(b"{\\b1}")),
    (b"\\b", Escape::Text(b"{\\b0}")),
    (b"\\U", Escape::Text(b"{\\u1}")),
    (b"\\u", Escape::Text(b"{\\u0}")),
    (b"\\C", Escape::Skip),
    (b"\\F", Escape::Skip),
];

/// The ASS text of a packet, as the decoder makes it: the text after the second blank of the packet, or nothing when there
/// is no second blank.
fn decode_checked(packet: &[u8]) -> (Option<Vec<u8>>, bool) {
    let rest = skip_blanks(packet);
    let Some(first) = rest.iter().position(|&b| b == b' ') else {
        return (None, false);
    };
    let Some(after_first) = rest.get(first + 1..) else {
        return (None, false);
    };
    let Some(second) = after_first.iter().position(|&b| b == b' ') else {
        return (None, false);
    };
    let Some(text) = after_first.get(second + 1..) else {
        return (None, false);
    };
    let (ass, exact) = ass_text_checked(text);
    (Some(ass), exact)
}

/// One queued line of the file (a packet): its bytes, with its continuation lines, and its place in the file.
struct Packet {
    line: usize,
    offset: u64,
    bytes: Vec<u8>,
}

/// Reads a JACOsub file.
///
/// # Errors
///
/// [`Malformed`] for a file above the memory limit or more cues than the limit.
pub fn parse_jacosub(data: &[u8]) -> Result<Subtitles, Malformed> {
    parse_jacosub_checked(data).map(|(subtitles, _)| subtitles)
}

/// Reads a JACOsub file and reports whether every header, timing, continuation, and escape matches `jellyfin-ffmpeg`'s
/// `jacosub` demuxer and decoder without fallback edge cases.
///
/// # Errors
///
/// [`Malformed`] for a file above the memory limit or more cues than the limit.
pub(crate) fn parse_jacosub_checked(data: &[u8]) -> Result<(Subtitles, bool), Malformed> {
    let mut out = Subtitles::default();
    let mut exact = !data.starts_with(b"ID3")
        && !data.starts_with(&[0xEF, 0xBB, 0xBF])
        && !data.starts_with(&[0xFF, 0xFE])
        && !data.starts_with(&[0xFE, 0xFF])
        && !data.contains(&b'\r')
        && !data.contains(&0)
        && !probe::has_unsafe_control_bytes(data);
    let mut lossy = false;
    let mut timeres = DEFAULT_TIMERES;
    let mut shift = 0i64;
    let mut shift_set = false;
    let mut packets: Vec<Packet> = Vec::new();
    let mut merge = false;
    for line in Lines::new(data)? {
        let line = line?;
        if line.bytes.len() >= MAX_LINE_BYTES {
            exact = false;
        }
        let stored = stored_line(data, line);
        let blank_free = skip_blanks(stored);
        let timed = is_timed(blank_free);
        if !merge && c_timed_line(blank_free) != timed {
            exact = false;
        }
        if merge || timed {
            // a continuation joins the previous packet, as the reference's queue does
            match (merge, packets.last_mut()) {
                (true, Some(last)) => last.bytes.extend_from_slice(stored),
                _ => {
                    if packets.len() >= MAX_SUBTITLE_CUES {
                        return Err(Malformed::new(line.offset, "more cues than the limit"));
                    }
                    packets.push(Packet {
                        line: line.number,
                        offset: line.offset,
                        bytes: stored.to_vec(),
                    });
                }
            }
            merge = stored.len() > 1 && stored.ends_with(b"\\\n");
            continue;
        }
        let Some(command) = blank_free.strip_prefix(b"#") else {
            continue;
        };
        let Some(&letter) = command.first() else {
            continue;
        };
        let name: &[u8] = match letter.to_ascii_uppercase() {
            b'S' => b"SHIFT",
            b'T' => b"TIMERES",
            _ => continue,
        };
        let after_name = match command.get(..name.len()) {
            Some(prefix) if prefix.eq_ignore_ascii_case(name) => command.get(name.len()..).unwrap_or_default(),
            _ => command.get(1..).unwrap_or_default(),
        };
        let value = skip_blanks(after_name);
        if name == b"SHIFT" {
            if !shift_set {
                // an out-of-range shift is no shift (the reference's 0), with a warning
                shift = get_shift(timeres, value).unwrap_or_else(|OutOfRange| {
                    out.warn(line.number, "shift out of range; no shift");
                    0
                });
                shift_set = true;
            }
        } else {
            timeres = timeres_of(value);
        }
    }

    let mut cues: Vec<(usize, u64, i64, i64, Vec<u8>)> = Vec::new();
    for packet in &packets {
        let (start, duration) = match read_ts(&packet.bytes, shift, timeres) {
            Ok(Some(timing)) => timing,
            Ok(None) => {
                exact = false;
                (0, 0)
            }
            Err(OutOfRange) => {
                out.warn(packet.line, "time out of range; dropped");
                continue;
            }
        };
        let (decoded, escapes_exact) = decode_checked(&packet.bytes);
        if !escapes_exact {
            exact = false;
        }
        let Some(text) = decoded else {
            exact = false;
            continue;
        };
        cues.push((packet.line, packet.offset, start, duration, text));
    }
    let has_neg_dur = cues.iter().any(|c| c.3 < 0);
    let unsorted_starts = cues.windows(2).any(|w| matches!(w, [a, b] if a.2 > b.2));
    if has_neg_dur && unsorted_starts {
        exact = false;
    }
    // a negative duration takes the next packet's start, as the queue's finalize does
    let starts: Vec<i64> = cues.iter().map(|c| c.2).collect();
    for (index, cue) in cues.iter_mut().enumerate() {
        if cue.3 < 0 {
            if let Some(&next) = starts.get(index + 1) {
                if let Some(duration) = next.checked_sub(cue.2).filter(|&d| d >= 0) {
                    cue.3 = duration;
                }
            }
        }
    }
    // A negative start is not moved (the reference writes it as garbage), so the cue is dropped with a warning.
    let mut events = Vec::with_capacity(cues.len());
    for (line, offset, start, duration, text) in cues {
        let Some(start_ms) = u64::try_from(start)
            .ok()
            .and_then(|s| s.checked_mul(MS_PER_CENTISECOND))
        else {
            out.warn(line, "negative or out-of-range start; dropped");
            continue;
        };
        let end = u64::try_from(duration)
            .ok()
            .and_then(|d| d.checked_mul(MS_PER_CENTISECOND))
            .and_then(|d| start_ms.checked_add(d));
        events.push(Timed {
            line,
            offset,
            start: start_ms,
            end,
            text: text_of(&text, &mut lossy),
            keeps_empty_text: true,
        });
    }
    finish_timed(events, &mut out)?;
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    if !out.warnings.is_empty() {
        exact = false;
    }
    Ok((out, exact))
}

/// The line as the reference stores it: at most 511 bytes, then its newline (`\n`, or the `\r` of a CRLF) when the line is
/// short enough to keep it.
fn stored_line<'a>(data: &'a [u8], line: Line<'_>) -> &'a [u8] {
    let len = line.bytes.len();
    let Ok(start) = usize::try_from(line.offset) else {
        return &[];
    };
    let after = start.checked_add(len).and_then(|at| data.get(at));
    let newline = matches!(after, Some(b'\n') | Some(b'\r')) && len < MAX_LINE_BYTES;
    let Some(end) = start
        .checked_add(len.min(MAX_LINE_BYTES))
        .and_then(|e| e.checked_add(usize::from(newline)))
    else {
        return &[];
    };
    data.get(start..end).unwrap_or_default()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn cues(text: &str) -> Subtitles {
        parse_jacosub(text.as_bytes()).expect("a readable JACOsub file")
    }

    fn spans(sub: &Subtitles) -> Vec<(u64, u64, &str)> {
        sub.cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect()
    }

    #[test]
    fn jacosub_frames_are_thirtieths_of_a_second_by_default() {
        // `j02_at_form`: @30 is 1 s, @100 is 3.33 s
        let sub = cues("@30 @90 - frames\n@100 @130 - more\n");
        assert_eq!(spans(&sub), vec![(1000, 3000, "- frames"), (3330, 4330, "- more")]);
    }

    #[test]
    fn jacosub_the_first_word_of_a_text_is_a_directive_and_is_dropped() {
        // `j01_basic`: `Hello` is a directive word
        let sub = cues("0:00:01.00 0:00:03.00 Hello world\n");
        assert_eq!(spans(&sub), vec![(1000, 3000, "world")]);
    }

    #[test]
    fn jacosub_alignment_directives_become_an_tags() {
        // `j05_directives`: `VB` with the default `JC`, `VT JC`, `JR` alone, `VM` with the default `JC`
        let sub = cues(
            "@30 @60 VB JL Bottom left\n@60 @90 VT JC Top centre\n@90 @120 JR right side\n@120 @150 VM middle here\n",
        );
        assert_eq!(
            sub.cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
            vec![
                "{\\an2}JL Bottom left",
                "{\\an8}JC Top centre",
                "{\\an3}right side",
                "{\\an5}middle here"
            ]
        );
    }

    #[test]
    fn jacosub_escapes_become_ass_tags() {
        // `j06_escapes`, after the directive word: `\I` italic, `\B` bold, `~` hard space, `\~` tilde
        let sub = cues("@30 @60 a\\nb \\I it \\i \\B bold\\b ~tilde \\~ x \\u und\\U\n");
        assert_eq!(
            sub.cues[0].text,
            "{\\i1} it {\\i0} {\\b1} bold{\\b0} {\\h}tilde ~ x {\\u0} und{\\u1}"
        );
    }

    #[test]
    fn jacosub_a_continuation_line_joins_the_text() {
        // `j07_continuation`: the backslash and the newline are dropped, the blanks of the next line too
        let sub = cues("@30 @60 first part\\\n   second part\n");
        assert_eq!(sub.cues[0].text, "partsecond part");
    }

    #[test]
    fn jacosub_shift_and_timeres_move_the_times() {
        // `j03_shift` (2.5 is 2 s and 5 frames), `j16_shift_frac` (1:10 is 10 frames and 1 s), `j04_timeres`
        let sub = cues("#SHIFT 2.5\n0:00:01.00 0:00:02.00 - x\n");
        assert_eq!(spans(&sub), vec![(3160, 4160, "- x")]);
        let sub = cues("#SHIFT 1:10\n@0 @30 - shifted\n");
        assert_eq!(spans(&sub), vec![(1330, 2330, "- shifted")]);
        let sub = cues("#TIMERES 100\n@100 @200 - text\n");
        assert_eq!(spans(&sub), vec![(1000, 2000, "- text")]);
    }

    #[test]
    fn jacosub_a_single_number_shift_is_no_shift() {
        // `j09_shift_one`: `-1` is cleared by the reference
        let sub = cues("#SHIFT -1\n@30 @60 - neg\n");
        assert_eq!(spans(&sub), vec![(1000, 2000, "- neg")]);
    }

    #[test]
    fn jacosub_a_timed_line_without_text_or_with_a_backward_frame_range_is_skipped() {
        // `j12_timed_no_text`, `j14_backwards`: the words `ok` and `tail` are directives, so the texts are empty
        let sub = cues("0:00:01.00 0:00:02.00\n0:00:03.00 0:00:04.00 tail\n@60 @30 backwards\n@30 @60 ok\n");
        assert_eq!(spans(&sub), vec![(1000, 2000, ""), (3000, 4000, "")]);
    }

    #[test]
    fn jacosub_an_empty_text_is_still_a_cue() {
        // `j10_empty_text`: the second cue's text is the directive word `next`, so it is empty
        let sub = cues("@60 @90 next\n");
        assert_eq!(spans(&sub), vec![(2000, 3000, "")]);
    }

    #[test]
    fn jacosub_truncated_and_huge_inputs_do_not_panic() {
        let full = "#SHIFT 2.5\n@30 @90 frames\n";
        for n in 0..full.len() {
            let _ = parse_jacosub(&full.as_bytes()[..n]);
        }
        let _ = parse_jacosub(b"#SHIFT 99999999999999999999.99999999\n@4294967295 @4294967295 x\n");
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_jacosub(&data);
        }

        #[test]
        fn timing_soup_never_panics(text in "[0-9:.@#SHIFT TIMERES\\\\\\n a-zA-Z~-]{0,300}") {
            let _ = parse_jacosub(text.as_bytes());
        }
    }
    #[test]
    fn jacosub_a_forty_digit_field_in_a_timing_line_drops_that_cue_with_a_warning() {
        // the timed form with a 40-digit frame field, and the frame form with a 40-digit frame
        let digits = "1".repeat(40);
        let sub = cues(&format!("0:00:01.{digits} 0:00:02.00 - x\n@30 @60 - ok\n"));
        assert_eq!(spans(&sub), vec![(1000, 2000, "- ok")]);
        assert_eq!(sub.warnings.len(), 1);
        let sub = cues(&format!("@{digits} @60 - x\n@30 @60 - ok\n"));
        assert_eq!(spans(&sub), vec![(1000, 2000, "- ok")]);
        assert_eq!(sub.warnings.len(), 1);
    }

    #[test]
    fn jacosub_a_forty_digit_timeres_is_the_default() {
        // `#TIMERES` that does not fit is invalid: 30 frames a second, as the reference's invalid value
        let digits = "9".repeat(40);
        let sub = cues(&format!("#TIMERES {digits}\n@30 @60 - x\n"));
        assert_eq!(spans(&sub), vec![(1000, 2000, "- x")]);
    }

    #[test]
    fn jacosub_a_forty_digit_shift_is_no_shift_with_a_warning() {
        // `#SHIFT` with a 40-digit number: no shift, and a warning
        let digits = "5".repeat(40);
        let sub = cues(&format!("#SHIFT {digits}\n@30 @60 - x\n"));
        assert_eq!(spans(&sub), vec![(1000, 2000, "- x")]);
        assert_eq!(sub.warnings.len(), 1);
        let sub = cues(&format!("#SHIFT 1.{digits}\n@30 @60 - x\n"));
        assert_eq!(spans(&sub), vec![(1000, 2000, "- x")]);
        assert_eq!(sub.warnings.len(), 1);
    }

    #[test]
    fn jacosub_a_frame_count_beyond_a_c_int_drops_the_cue() {
        // the reference would wrap it to a negative time; sme drops that cue
        let sub = cues("@3000000000 @3000000001 - x\n@30 @60 - ok\n");
        assert_eq!(spans(&sub), vec![(1000, 2000, "- ok")]);
        assert_eq!(sub.warnings.len(), 1);
    }

    #[test]
    fn jacosub_probe_matches_upstream_rules() {
        assert_eq!(probe_score(b"# comment\n0:00:01.00 0:00:02.00 hi\n"), 51);
        assert_eq!(probe_score(b"\xEF\xBB\xBF# comment\n@30 @60 hi\n"), 51);
        assert_eq!(probe_score(b"@30 @60 hi\n"), 51);
        assert_eq!(probe_score(b"@60 @30 hi\n"), 0);
        assert_eq!(probe_score(b"@-1 @5 hi\n"), 51);
        assert_eq!(probe_score(b"# only comments\n# nothing timed\n"), 0);
        assert_eq!(probe_score(b"0:00:01.00 0:00:02.00\n"), 0);
        assert_eq!(probe_score(b"0:00:01.00 0:00:02.00 \n"), 0);
        assert_eq!(probe_score(b"0:00:01.00 0:00:02.00 \n# next\n"), 51);
        let (_, exact_crlf) = parse_jacosub_checked(b"# c\r\n@30 @60 hi\r\n").unwrap();
        assert!(!exact_crlf);
        let (_, exact_clock) = parse_jacosub_checked(b"# c\n@30 @60 - a\\Db\n").unwrap();
        assert!(!exact_clock);
        let (_, exact_unsorted_neg) =
            parse_jacosub_checked(b"# c\n0:00:03.00 0:00:01.00 a\n0:00:01.00 0:00:02.00 b\n0:00:05.00 0:00:06.00 c\n")
                .unwrap();
        assert!(!exact_unsorted_neg);
    }
}
