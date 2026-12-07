// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2008 Michael Niedermayer
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) 2014 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: ported to Rust as FFmpeg-matching subtitle demuxer probing (SUB-03a), 2026-11-15.
// Derived from: ffmpeg/libavformat/format.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/subtitles.h @ 1041abdc962f
// Derived from: ffmpeg/libavformat/assdec.c @ 1041abdc962f

//! FFmpeg-matching demuxer probe competition (`av_probe_input_buffer2` / `av_probe_input_format3`) and C `sscanf` /
//! `ff_subtitles_next_line` helpers shared by subtitle-to-SubRip converters.

/// `AVPROBE_SCORE_MAX`: format uniquely identified by content.
pub(crate) const AVPROBE_SCORE_MAX: u8 = 100;
/// `AVPROBE_SCORE_EXTENSION`: score for file extension or moderate signature.
pub(crate) const AVPROBE_SCORE_EXTENSION: u8 = 50;
/// `AVPROBE_SCORE_RETRY`: minimum probe window score required to stop expanding the probe buffer.
pub(crate) const AVPROBE_SCORE_RETRY: u8 = 25;

/// `PROBE_BUF_MIN`: initial probe buffer size in bytes (`format.c`).
const PROBE_BUF_MIN: usize = 2048;
/// `PROBE_BUF_MAX`: maximum probe buffer size in bytes (`format.c`, 1 MiB).
const PROBE_BUF_MAX: usize = 1 << 20;

/// One demuxer entry in `av_probe_input_format3`.
pub(crate) struct DemuxerProbe {
    /// Short demuxer name (`AVInputFormat.name`).
    pub name: &'static str,
    /// Comma-separated file extensions (`AVInputFormat.extensions`), or empty.
    pub extensions: &'static [&'static str],
    /// Probe callback returning `0..=100` on the NUL-delimited window bytes.
    pub probe: fn(&[u8]) -> u8,
}

impl DemuxerProbe {
    fn matches_extension(&self, extension: &str) -> bool {
        self.extensions.iter().any(|ext| ext.eq_ignore_ascii_case(extension))
    }
}

/// Slice up to the first NUL byte, matching C string functions reading FFmpeg's NUL-padded probe buffer.
pub(crate) fn c_str(data: &[u8]) -> &[u8] {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    data.get(..end).unwrap_or(data)
}

/// `ff_subtitles_next_line` (`libavformat/subtitles.h:205-216`): byte count to advance from `ptr` to the next line or
/// end of string, stopping at NUL and handling LF, CRLF, or standalone CR (and runs of CR before LF).
pub(crate) fn next_line_start(ptr: &[u8]) -> usize {
    let s = c_str(ptr);
    let mut n = s.iter().position(|&b| b == b'\r' || b == b'\n').unwrap_or(s.len());
    while s.get(n) == Some(&b'\r') {
        n += 1;
    }
    if s.get(n) == Some(&b'\n') {
        n += 1;
    }
    n
}

/// True if `b` is treated as white space by C `isspace()` in the POSIX/C locale.
pub(crate) fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Skips zero or more C whitespace bytes (what spaces in a `sscanf` format string match).
pub(crate) fn skip_c_space(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&b| is_c_space(b)).count();
    s.get(n..).unwrap_or_default()
}

/// Matches C `sscanf` `%d` or `%<max_width>d` (leading C whitespace skipped, optional `+`/`-` counting toward width, at
/// least one ASCII digit). Returns `None` if no valid integer is matched; otherwise returns the remaining slice.
pub(crate) fn scan_c_int(s: &[u8], max_width: Option<usize>) -> Option<(i64, &[u8])> {
    let s = skip_c_space(s);
    let limit = max_width.unwrap_or(usize::MAX);
    if limit == 0 {
        return None;
    }
    let mut at = 0;
    let mut negative = false;
    match s.first() {
        Some(&b'-') => {
            negative = true;
            at = 1;
        }
        Some(&b'+') => {
            at = 1;
        }
        _ => {}
    }
    if at >= limit {
        return None;
    }
    let mut digits = 0usize;
    let mut acc: u64 = 0;
    while at < limit {
        let Some(&b) = s.get(at) else {
            break;
        };
        if !b.is_ascii_digit() {
            break;
        }
        acc = acc.saturating_mul(10).saturating_add(u64::from(b - b'0'));
        at += 1;
        digits += 1;
    }
    if digits == 0 {
        return None;
    }
    let capped = i64::try_from(acc).unwrap_or(i64::MAX);
    let val = if negative { -capped } else { capped };
    Some((val, s.get(at..).unwrap_or_default()))
}

/// Matches C `sscanf` `%u` or `%<max_width>u` (same prefix syntax as `%d` in glibc `sscanf`, returning remaining slice).
pub(crate) fn scan_c_uint(s: &[u8], max_width: Option<usize>) -> Option<(u64, &[u8])> {
    let (signed, rest) = scan_c_int(s, max_width)?;
    let unsigned = if signed < 0 {
        u64::MAX - u64::try_from(-(signed + 1)).unwrap_or(0)
    } else {
        u64::try_from(signed).unwrap_or(0)
    };
    Some((unsigned, rest))
}

/// Matches C `strtol(buf, &pbuf, 10)` returning `(value, rest)` when at least one digit was parsed.
pub(crate) fn strtol_base10(s: &[u8]) -> Option<(i64, &[u8])> {
    scan_c_int(s, None)
}

/// Single `av_probe_input_format3` pass (`libavformat/format.c:156-236`) over `window` and `extension`.
fn probe_once(extension: &str, window: &[u8], demuxers: &[DemuxerProbe]) -> Option<(&'static str, u8)> {
    let mut winner: Option<&'static str> = None;
    let mut score_max: u8 = 0;
    for demuxer in demuxers {
        let mut score = (demuxer.probe)(window);
        if demuxer.matches_extension(extension) {
            score = score.max(1);
        }
        if score > score_max {
            score_max = score;
            winner = Some(demuxer.name);
        } else if score == score_max {
            winner = None;
        }
    }
    winner.map(|name| (name, score_max))
}

/// `av_probe_input_buffer2` + `av_probe_input_format2` (`libavformat/format.c:238-345`) across doubling windows from
/// `2048` up to `1 MiB`. Returns `None` if no demuxer wins uniquely with score strictly above `AVPROBE_SCORE_RETRY`
/// (`25`), so weak/extension-only or tied detections always fall back to FFmpeg.
pub(crate) fn detect(extension: &str, data: &[u8], demuxers: &[DemuxerProbe]) -> Option<(&'static str, u8)> {
    if data.starts_with(b"ID3") {
        return None;
    }
    let mut probe_size = PROBE_BUF_MIN;
    while probe_size <= PROBE_BUF_MAX {
        let end = data.len().min(probe_size);
        let window = data.get(..end).unwrap_or(data);
        let eof = data.len() < probe_size;
        if let Some((name, score)) = probe_once(extension, window, demuxers)
            && score > AVPROBE_SCORE_RETRY
        {
            return Some((name, score));
        }
        if eof || probe_size >= PROBE_BUF_MAX {
            break;
        }
        probe_size = (probe_size << 1).min(PROBE_BUF_MAX);
    }
    None
}

/// `ass_probe` (`libavformat/assdec.c:36-50`): optional UTF-8 BOM, `\r`/`\n` skipped, then `[Script Info]`.
pub(crate) fn ass_probe_score(data: &[u8]) -> u8 {
    let mut s = c_str(data);
    s = s.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(s);
    while matches!(s.first(), Some(b'\r' | b'\n')) {
        s = s.get(1..).unwrap_or_default();
    }
    if s.starts_with(b"[Script Info]") {
        AVPROBE_SCORE_MAX
    } else {
        0
    }
}

/// True if `bytes` has any ASCII control byte below `0x20` other than `\t`, `\n`, `\r` (which C `isspace()` or
/// `sscanf` whitespace can skip differently from line-splitting parsers).
pub(crate) fn has_unsafe_control_bytes(bytes: &[u8]) -> bool {
    bytes.iter().any(|&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'))
}

/// True if `bytes` contains a `\r` that is not immediately followed by `\n`.
pub(crate) fn has_standalone_cr(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .enumerate()
        .any(|(i, &b)| b == b'\r' && bytes.get(i + 1) != Some(&b'\n'))
}
