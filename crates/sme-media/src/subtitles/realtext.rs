// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) 2012-2013 Clément Bœsch <u pkh me>
// Copyright (c) Stratos Contributors. Modified: ported to Rust as a RealText reader (A4), 2026-10-31.
// Derived from: ffmpeg/libavformat/realtextdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/subtitles.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/realtextdec.c @ 1041abdc962f

//! RealText (`.rt`) subtitles (A4): what `realtext_read_header` makes of a file (the `<window>` tag as the header, a new
//! event at every `<time begin=.. end=..>` tag, every other chunk appended to the last event, then the subtitle
//! queue's sort, duration fill and duplicate drop) and what the RealText decoder makes of each event (tags dropped,
//! `<br>` to `\N`, white space collapsed).
//!
//! Times are in the demuxer's time base, 1/100 s (`*_cs`). The SMIL chunk scanner is the one of [`super::sami`];
//! work is linear in the file size, no recursion, no regular expressions.

use super::sami::{attr_value, is_space, next_chunk, starts_with_ci};
use crate::limits;
use crate::malformed::Malformed;

/// The default event duration when neither `end` nor the window's `duration` gives one: `read_ts("60")`.
const DEFAULT_DURATION_CS: i64 = 6000;

/// One RealText event, in the order the demuxer returns them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealTextCue {
    /// Start in 1/100 s (the packet's pts).
    pub start_cs: i64,
    /// Duration in 1/100 s (the packet's duration; 0 for text before the first `<time>` tag).
    pub duration_cs: i64,
    /// Byte offset of the event's first chunk in the file (the packet's pos), -1 for text before the first `<time>`.
    pub pos: i64,
    /// The event as the demuxer stores it: the `<time>` tag and everything up to the next one.
    pub text: Vec<u8>,
    /// The decoder's ASS dialogue text for the event.
    pub ass_text: Vec<u8>,
}

/// A read RealText file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealTextSubtitles {
    /// The `<window ...>` tag (the stream's extradata), when the file has one.
    pub header: Option<Vec<u8>>,
    /// Events sorted by start and position, duplicates dropped.
    pub cues: Vec<RealTextCue>,
}

/// `realtext_probe`: the first 7 bytes (after a UTF-8 byte order mark) are `<window`, in any case.
pub fn probe(data: &[u8]) -> bool {
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(data);
    starts_with_ci(data, b"<window")
}

/// C `sscanf` `%u` at `pos`: white space, an optional sign, at least one digit. The value is the C `int` the
/// reference stores (`strtoul` saturating at 2^64 - 1, negated for `-`, cut to 32 bits).
fn scan_u(s: &[u8], pos: &mut usize) -> Option<i64> {
    let mut i = *pos;
    while s.get(i).copied().is_some_and(is_space) {
        i += 1;
    }
    let negative = match s.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits_start = i;
    let mut value: u64 = 0;
    while let Some(digit) = s.get(i).filter(|b| b.is_ascii_digit()) {
        value = value.saturating_mul(10).saturating_add(u64::from(digit - b'0'));
        i += 1;
    }
    if i == digits_start {
        return None;
    }
    *pos = i;
    let value = if negative { value.wrapping_neg() } else { value };
    // The low 32 bits, read as the C `int` they land in.
    let low = u32::try_from(value & 0xffff_ffff).ok()?;
    Some(i64::from(i32::from_ne_bytes(low.to_ne_bytes())))
}

/// C `sscanf` with a pattern of `%u` fields separated by single literal bytes: the fields read, stopping at the
/// first mismatch (`sscanf`'s return value is their count).
fn scan_fields(s: &[u8], separators: &[u8]) -> Vec<i64> {
    let mut pos = 0;
    let mut fields = Vec::with_capacity(separators.len() + 1);
    for index in 0..=separators.len() {
        let Some(value) = scan_u(s, &mut pos) else {
            break;
        };
        fields.push(value);
        let Some(separator) = separators.get(index) else {
            break;
        };
        if s.get(pos) != Some(separator) {
            break;
        }
        pos += 1;
    }
    fields
}

/// C `strtoll(s, NULL, 10)`: white space, a sign, digits, saturating at the `i64` range; 0 when nothing converts.
fn strtoll10(s: &[u8]) -> i64 {
    let mut i = 0;
    while s.get(i).copied().is_some_and(is_space) {
        i += 1;
    }
    let negative = s.get(i) == Some(&b'-');
    if matches!(s.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    let mut value: i64 = 0;
    while let Some(digit) = s.get(i).filter(|b| b.is_ascii_digit()) {
        let digit = i64::from(digit - b'0');
        value = if negative {
            value.saturating_mul(10).saturating_sub(digit)
        } else {
            value.saturating_mul(10).saturating_add(digit)
        };
        i += 1;
    }
    value
}

/// `read_ts`: `h:m:s.cs`, `h:m:s`, `m:s.cs`, `m:s`, `s.cs`, else whole seconds, in 1/100 s. The fraction is read as
/// a plain number of hundredths (`1.5` is 1.05 s), as in the reference.
fn read_ts(s: &[u8]) -> i64 {
    let f = scan_fields(s, b"::.");
    if let [hh, mm, ss, ms] = f[..] {
        return (hh * 3600 + mm * 60 + ss) * 100 + ms;
    }
    if let [hh, mm, ss, ..] = f[..] {
        return (hh * 3600 + mm * 60 + ss) * 100;
    }
    let f = scan_fields(s, b":.");
    if let [mm, ss, ms] = f[..] {
        return (mm * 60 + ss) * 100 + ms;
    }
    if let [mm, ss, ..] = f[..] {
        return (mm * 60 + ss) * 100;
    }
    let f = scan_fields(s, b".");
    if let [ss, ms] = f[..] {
        return ss * 100 + ms;
    }
    // `strtoll(s, NULL, 10) * 100ULL`, wrapping as the unsigned product does.
    strtoll10(s).wrapping_mul(100)
}

/// The value of `attr` in `tag` read with [`read_ts`], or `None` without the attribute.
fn attr_ts(tag: &[u8], attr: &[u8]) -> Option<i64> {
    attr_value(tag, attr).map(|at| read_ts(tag.get(at..).unwrap_or_default()))
}

/// The C `int` an `int64_t` lands in (`int duration = read_ts(..)`): the low 32 bits.
fn as_c_int(value: i64) -> i64 {
    let low = u32::try_from(value & 0xffff_ffff).unwrap_or(0);
    i64::from(i32::from_ne_bytes(low.to_ne_bytes()))
}

/// `rt_event_to_ass`: tags dropped except `<br>`/`<br/>` (to `\N`), runs of white space to one space, nothing
/// after a `<` without a closing `>`.
pub fn event_to_ass(event: &[u8]) -> Vec<u8> {
    // The C string ends at the first NUL.
    let event = event.split(|b| *b == 0).next().unwrap_or_default();
    let mut out = Vec::with_capacity(event.len());
    let mut prev_is_space = true;
    let mut p = 0;
    while let Some(&byte) = event.get(p) {
        if byte != b'<' {
            if !is_space(byte) {
                out.push(byte);
            } else if !prev_is_space {
                out.push(b' ');
            }
            prev_is_space = is_space(byte);
        } else {
            let rest = event.get(p..).unwrap_or_default();
            let Some(close) = rest.iter().position(|b| *b == b'>') else {
                break;
            };
            if starts_with_ci(rest, b"<br/>") || starts_with_ci(rest, b"<br>") {
                out.extend_from_slice(b"\\N");
            }
            p += close;
        }
        p += 1;
    }
    out
}

/// One event of the demuxer's queue before it is finalised.
struct Queued {
    pts: i64,
    duration: i64,
    pos: i64,
    data: Vec<u8>,
}

/// Reads a RealText file like `realtext_read_header` and the subtitle queue, and decodes every event like the
/// RealText decoder.
///
/// # Errors
///
/// [`Malformed`] for a file above the size limit, more events than the cue limit, a second `<window>` tag (the
/// reference's `AVERROR_INVALIDDATA`) and UTF-16 files (the reference converts them; not modelled).
pub fn parse(data: &[u8]) -> Result<RealTextSubtitles, Malformed> {
    if u64::try_from(data.len()).map_or(true, |len| len > limits::MAX_PROBE_MEMORY_PER_FILE) {
        return Err(Malformed::new(0, "RealText file larger than the limit"));
    }
    if data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]) {
        return Err(Malformed::new(0, "UTF-16 RealText file is not modelled"));
    }
    // The reader skips a byte order mark; positions stay file offsets.
    let bom = if data.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let text = data.get(bom..).unwrap_or_default();
    let mut pos = 0_usize;
    let mut cached = 0_u8;
    let mut chunk = Vec::new();
    let mut header: Option<Vec<u8>> = None;
    let mut duration = DEFAULT_DURATION_CS;
    let mut queue: Vec<Queued> = Vec::new();
    // `while (!ff_text_eof(&tr))`: the reader only sees the end after a read past it, so the loop ends when a chunk
    // comes back empty (a cached last `<` still becomes the chunk `<>`, as in the reference).
    loop {
        let chunk_pos = pos.saturating_sub(usize::from(cached != 0)).saturating_add(bom);
        chunk.clear();
        if next_chunk(text, &mut pos, &mut cached, &mut chunk) == 0 {
            break;
        }
        if starts_with_ci(&chunk, b"<window") {
            if header.is_some() {
                return Err(Malformed::new(offset(chunk_pos), "second RealText <window> tag"));
            }
            if let Some(value) = attr_ts(&chunk, b"duration") {
                duration = as_c_int(value);
            }
            header = Some(chunk.clone());
        } else if starts_with_ci(&chunk, b"<time") {
            if queue.len() >= limits::MAX_SUBTITLE_CUES {
                return Err(Malformed::new(offset(chunk_pos), "more RealText events than the limit"));
            }
            let pts = attr_ts(&chunk, b"begin").unwrap_or(0);
            let end = attr_ts(&chunk, b"end");
            let duration = match end {
                Some(end) if end > pts && end.checked_sub(pts).is_some() => end - pts,
                _ => duration,
            };
            queue.push(Queued {
                pts,
                duration,
                pos: i64::try_from(chunk_pos).unwrap_or(i64::MAX),
                data: chunk.clone(),
            });
        } else if let Some(last) = queue.last_mut() {
            last.data.extend_from_slice(&chunk);
        } else {
            // Merging into an empty queue makes a new packet with the queue's defaults.
            queue.push(Queued {
                pts: 0,
                duration: 0,
                pos: -1,
                data: chunk.clone(),
            });
        }
    }
    // `ff_subtitles_queue_finalize`: sort by pts then pos; durations are never negative here, so none is filled;
    // then repeats (same pts, duration and text up to a NUL) are dropped.
    queue.sort_by_key(|q| (q.pts, q.pos));
    let mut cues: Vec<RealTextCue> = Vec::with_capacity(queue.len());
    for q in queue {
        let c_text = |d: &[u8]| d.split(|b| *b == 0).next().unwrap_or_default().to_vec();
        let repeat = cues.last().is_some_and(|last| {
            last.start_cs == q.pts && last.duration_cs == q.duration && c_text(&last.text) == c_text(&q.data)
        });
        if !repeat {
            cues.push(RealTextCue {
                start_cs: q.pts,
                duration_cs: q.duration,
                pos: q.pos,
                ass_text: event_to_ass(&q.data),
                text: q.data,
            });
        }
    }
    Ok(RealTextSubtitles { header, cues })
}

fn offset(pos: usize) -> u64 {
    u64::try_from(pos).unwrap_or(u64::MAX)
}
