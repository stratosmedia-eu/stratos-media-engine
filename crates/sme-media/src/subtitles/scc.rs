// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2017 Paul B Mahol
// Copyright (c) 2012-2013 Clément Bœsch <u pkh me>
// Copyright (c) Stratos Contributors. Modified: ported to Rust as an SCC packet reader (A5), 2026-10-31.
// Derived from: ffmpeg/libavformat/sccdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/subtitles.c @ 1041abdc962f

//! Scenarist Closed Captions (`.scc`, A5): the packets `scc_read_header` makes of a file, reader only (no EIA-608
//! decoding). Every line `hh:mm:ss:ff` (or `;ff`) followed by 4-hex-digit words becomes a packet of `0xfc, b1, b2`
//! triplets at `(hh*3600 + mm*60 + ss)*1000 + ff*33` ms; a line is split before a `9420` that follows a `942c`
//! after more than four words. Then the subtitle queue's sort, duration fill and duplicate drop.
//!
//! Like the reference, the frame number is multiplied by 33 ms: no drop-frame arithmetic. Linear in the file size,
//! no recursion.

use crate::limits;
use crate::malformed::Malformed;

/// The reference reads lines into a 4096-byte buffer: at most 4095 bytes of a line are one line.
const MAX_LINE_BYTES: usize = 4095;
/// Bytes of the timecode and its separator skipped before the words (`lline += 12`).
const TIMECODE_BYTES: usize = 12;
/// The packet buffer holds at most this many bytes (`for (i = 0; i < 4095; i += 3)`).
const MAX_PACKET_BYTES: usize = 4095;

/// One SCC packet, in the order the demuxer returns them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SccPacket {
    /// Start in milliseconds (the packet's pts, time base 1/1000).
    pub pts_ms: i64,
    /// Duration in milliseconds (0 when none is known, as the packet's default).
    pub duration_ms: i64,
    /// Byte offset of the line in the file (the packet's pos).
    pub pos: i64,
    /// `0xfc, b1, b2` triplets, one per word.
    pub data: Vec<u8>,
}

/// `scc_probe`: after any `\r`/`\n`, the file starts with `Scenarist_SCC V1.0` (case matters).
pub fn probe(data: &[u8]) -> bool {
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(data);
    let start = data
        .iter()
        .position(|b| *b != b'\r' && *b != b'\n')
        .unwrap_or(data.len());
    data.get(start..)
        .is_some_and(|rest| rest.starts_with(b"Scenarist_SCC V1.0"))
}

/// C `sscanf` `%d` at `pos`: white space, a sign, digits (`strtol` saturating), stored in an `int` (low 32 bits).
fn scan_d(s: &[u8], pos: &mut usize) -> Option<i64> {
    let mut i = *pos;
    while s.get(i).is_some_and(|b| *b == b' ' || (b'\t'..=b'\r').contains(b)) {
        i += 1;
    }
    let negative = s.get(i) == Some(&b'-');
    if matches!(s.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    let start = i;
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
    if i == start {
        return None;
    }
    *pos = i;
    let low = u32::try_from(value & 0xffff_ffff).ok()?;
    Some(i64::from(i32::from_ne_bytes(low.to_ne_bytes())))
}

/// `sscanf(line, "%d:%d:%d%*[:;]%d")`: the timecode in ms when all four fields convert.
fn timecode_ms(line: &[u8]) -> Option<i64> {
    let mut pos = 0;
    let hh = scan_d(line, &mut pos)?;
    (line.get(pos) == Some(&b':')).then_some(())?;
    pos += 1;
    let mm = scan_d(line, &mut pos)?;
    (line.get(pos) == Some(&b':')).then_some(())?;
    pos += 1;
    let ss = scan_d(line, &mut pos)?;
    let separators = line.get(pos..)?.iter().take_while(|b| matches!(b, b':' | b';')).count();
    if separators == 0 {
        return None;
    }
    pos += separators;
    let fs = scan_d(line, &mut pos)?;
    Some((hh * 3600 + mm * 60 + ss) * 1000 + fs * 33)
}

/// `convert`: a hex digit's value, other bytes as the reference's `uint8_t` arithmetic gives them.
fn convert(x: u8) -> u8 {
    if x >= b'a' {
        x.wrapping_sub(b'a' - 10)
    } else if x >= b'A' {
        x.wrapping_sub(b'A' - 10)
    } else {
        x.wrapping_sub(b'0')
    }
}

/// The byte value of two hex characters as `convert(lo) | convert(hi) << 4` cut to 8 bits.
fn word_byte(hi: u8, lo: u8) -> u8 {
    convert(lo) | (convert(hi) << 4)
}

/// One line as `ff_subtitles_read_line` returns it: `Ok(bytes)` or `Err(())` for a NUL (`AVERROR_INVALIDDATA`).
/// Advances `pos` past the line and its `\r`/`\n` run.
fn read_line<'a>(data: &'a [u8], pos: &mut usize) -> Result<&'a [u8], ()> {
    let start = *pos;
    let mut end = start;
    loop {
        if end - start >= MAX_LINE_BYTES {
            break;
        }
        match data.get(end) {
            None => {
                *pos = end;
                return Ok(data.get(start..end).unwrap_or_default());
            }
            Some(0) => {
                *pos = end + 1;
                return Err(());
            }
            Some(b'\r' | b'\n') => {
                *pos = end + 1;
                let line = data.get(start..end).unwrap_or_default();
                while data.get(*pos) == Some(&b'\r') {
                    *pos += 1;
                }
                if data.get(*pos) == Some(&b'\n') {
                    *pos += 1;
                }
                return Ok(line);
            }
            Some(_) => end += 1,
        }
    }
    *pos = end;
    let line = data.get(start..end).unwrap_or_default();
    while data.get(*pos) == Some(&b'\r') {
        *pos += 1;
    }
    if data.get(*pos) == Some(&b'\n') {
        *pos += 1;
    }
    Ok(line)
}

/// Reads an SCC file into packets like `scc_read_header` and `ff_subtitles_queue_finalize`.
///
/// # Errors
///
/// [`Malformed`] for a file above the size limit, more packets than the cue limit, and UTF-16 files (the reference
/// converts them; not modelled).
pub fn parse(data: &[u8]) -> Result<Vec<SccPacket>, Malformed> {
    if u64::try_from(data.len()).map_or(true, |len| len > limits::MAX_PROBE_MEMORY_PER_FILE) {
        return Err(Malformed::new(0, "SCC file larger than the limit"));
    }
    if data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]) {
        return Err(Malformed::new(0, "UTF-16 SCC file is not modelled"));
    }
    let mut pos = if data.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let mut queue: Vec<SccPacket> = Vec::new();
    // Index in `queue` of the packet `sub` points to (the last one inserted).
    let mut last: Option<usize> = None;
    let mut out: Vec<u8> = Vec::with_capacity(MAX_PACKET_BYTES);
    loop {
        let line_pos = pos;
        let line = read_line(data, &mut pos);
        let at_end = pos >= data.len();
        let line = match line {
            Ok(line) if line.len() > 13 => line,
            _ if at_end => break,
            _ => continue,
        };
        let Some(mut ts) = timecode_ms(line) else {
            if at_end {
                break;
            }
            continue;
        };
        if let Some(packet) = last.and_then(|index| queue.get_mut(index)) {
            packet.duration_ms = ts.wrapping_sub(packet.pts_ms);
        }
        let mut packet_pos = i64::try_from(line_pos).unwrap_or(i64::MAX);
        out.clear();
        let words = line.get(TIMECODE_BYTES..).unwrap_or_default();
        // `av_strtok(.., " ")`: tokens between runs of spaces; `rest` is what `saveptr` points to after a token.
        let mut rest = words;
        loop {
            if out.len() >= MAX_PACKET_BYTES {
                break;
            }
            let skip = rest.iter().take_while(|b| **b == b' ').count();
            rest = rest.get(skip..).unwrap_or_default();
            if rest.is_empty() {
                break;
            }
            let token_len = rest.iter().position(|b| *b == b' ').unwrap_or(rest.len());
            let token = rest.get(..token_len).unwrap_or_default();
            // `saveptr`: one byte past the delimiter, or the end of the line.
            rest = rest.get(token_len.saturating_add(1)..).unwrap_or_default();
            let Some(&[c1, c2, c3, c4]) = token.get(..4) else {
                break;
            };
            let (o1, o2) = (word_byte(c1, c2), word_byte(c3, c4));
            let next_is_942c = rest.get(..4).is_some_and(|n| n.eq_ignore_ascii_case(b"942c"));
            if out.len() > 12 && o1 == 0x94 && o2 == 0x20 && next_is_942c {
                if queue.len() >= limits::MAX_SUBTITLE_CUES {
                    return Err(Malformed::new(offset(line_pos), "more SCC packets than the limit"));
                }
                let size = i64::try_from(out.len()).unwrap_or(0);
                queue.push(SccPacket {
                    pts_ms: ts,
                    duration_ms: size * 11,
                    pos: packet_pos,
                    data: out.clone(),
                });
                // The line's own packet below always follows, so `last` moves on to it.
                packet_pos = packet_pos.saturating_add(size);
                ts = ts.wrapping_add(size * 11);
                out.clear();
            }
            out.extend_from_slice(&[0xfc, o1, o2]);
        }
        if queue.len() >= limits::MAX_SUBTITLE_CUES {
            return Err(Malformed::new(offset(line_pos), "more SCC packets than the limit"));
        }
        queue.push(SccPacket {
            pts_ms: ts,
            duration_ms: 0,
            pos: packet_pos,
            data: out.clone(),
        });
        last = Some(queue.len() - 1);
        if at_end {
            break;
        }
    }
    Ok(finalize(queue))
}

/// `ff_subtitles_queue_finalize`: sort by pts then pos, fill negative durations from the next start, drop repeats
/// (same pts, duration and data up to the first NUL, as `strcmp` compares).
fn finalize(mut queue: Vec<SccPacket>) -> Vec<SccPacket> {
    queue.sort_by_key(|p| (p.pts_ms, p.pos));
    let starts: Vec<i64> = queue.iter().map(|p| p.pts_ms).collect();
    for (index, packet) in queue.iter_mut().enumerate() {
        if packet.duration_ms < 0
            && let Some(next) = starts.get(index + 1)
            && let Some(distance) = next.checked_sub(packet.pts_ms)
        {
            packet.duration_ms = distance;
        }
    }
    let c_string = |d: &[u8]| d.split(|b| *b == 0).next().unwrap_or_default().to_vec();
    let mut kept: Vec<SccPacket> = Vec::with_capacity(queue.len());
    for packet in queue {
        let repeat = kept.last().is_some_and(|l| {
            l.pts_ms == packet.pts_ms
                && l.duration_ms == packet.duration_ms
                && c_string(&l.data) == c_string(&packet.data)
        });
        if !repeat {
            kept.push(packet);
        }
    }
    kept
}

fn offset(pos: usize) -> u64 {
    u64::try_from(pos).unwrap_or(u64::MAX)
}
