// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) 2012-2013 Clément Bœsch <u pkh me>
// Copyright (c) 2010  Aurelien Jacobs <aurel@gnuage.org>
// Copyright (c) 2017 Clément Bœsch <u@pkh.me>
// Copyright (c) Stratos Contributors. Modified: ported to Rust as a SAMI reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/samidec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/subtitles.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/samidec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/htmlsubtitles.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/parseutils.c @ 1041abdc962f

//! SAMI (`.smi`) subtitles: what `sami_read_header` makes of a file (a header text, then one event per
//! `<SYNC Start=ms>` block with the text after it) and what the SAMI decoder makes of each event (`<P>` paragraphs, `<BR>`,
//! the speaker paragraph `ID=Source`, then HTML markup to ASS override tags).
//!
//! Works on bytes like the C code works on NUL-terminated strings. The scanner is linear: no
//! recursion on markup nesting, no regular expressions, a font tag stack of fixed depth 16. Differences, all refusals
//! ([`Malformed`]): UTF-16 files (the C reader converts them), a font colour spelled `random`, `bikeshed` or with an
//! `@alpha` suffix, and a `Start` value the demuxer refuses (`AVERROR_PATCHWELCOME`).

use super::html_colors::COLORS;
use crate::{limits, malformed::Malformed};

/// Size of every `AVBPrint` the decoder uses (`av_bprint_init(.., 0, 2048)`): 2047 bytes of text fit.
const DECODER_BUFFER_BYTES: usize = 2047;
/// Depth of the font tag stack (`struct font_tag stack[16]`): 15 levels usable.
const FONT_STACK: usize = 16;
/// Longest tag the markup scanner reads: `scantag` fills a 128-byte buffer.
const MAX_TAG_BYTES: usize = 128;
/// Longest font face name kept (`face[128]` including the NUL).
const MAX_FACE_BYTES: usize = 127;
/// Longest colour name or number `av_parse_color` copies (`color_string2[128]` including the NUL).
const MAX_COLOR_BYTES: usize = 127;
/// `INT64_MAX / 2`: a `Start` value at or beyond it (either sign) is refused.
const MAX_START_MS: i64 = i64::MAX / 2;

/// One SAMI event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamiCue {
    /// Start in milliseconds (`<SYNC Start=...>`; 0 when the attribute is missing).
    pub start_ms: i64,
    /// Duration in milliseconds: the distance to the next start; negative for the last event.
    pub duration_ms: i64,
    /// The event as the demuxer stores it: the `<SYNC>` tag and the markup up to the next `<SYNC>`.
    pub text: Vec<u8>,
    /// The ASS text the decoder makes of it, `None` when the decoder fails on the event (an empty `&nbsp;` paragraph or a
    /// text that outgrows the 2047-byte decoder buffer): the event is then not shown.
    pub ass_text: Option<Vec<u8>>,
}

/// A read SAMI file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamiSubtitles {
    /// Everything before the first `<SYNC>` (the stream's extradata).
    pub header: Vec<u8>,
    /// The events sorted by start, durations filled in, repeats dropped.
    pub cues: Vec<SamiCue>,
}

/// C `av_isspace`: space and `\t` to `\r`.
pub(super) fn is_space(byte: u8) -> bool {
    byte == b' ' || (b'\t'..=b'\r').contains(&byte)
}

/// The byte at `index`, or 0 past the end like the C string's terminator.
fn at(bytes: &[u8], index: usize) -> u8 {
    bytes.get(index).copied().unwrap_or(0)
}

/// Whether `bytes` starts with `prefix`, ASCII case ignored (`av_strncasecmp(..) == 0`).
pub(super) fn starts_with_ci(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes.len() >= prefix.len() && bytes.iter().zip(prefix).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// `av_stristr` from `from`: the index of the first case-insensitive match of the non-empty `needle`.
fn stristr(hay: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    let rest = hay.get(from..)?;
    rest.windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
        .map(|offset| from.saturating_add(offset))
}

/// `sami_probe`: the file starts with `<SAMI>` (after a UTF-8 byte order mark). UTF-16 files, which the C reader
/// converts first, are not recognised.
#[must_use]
pub fn probe(data: &[u8]) -> bool {
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(data);
    data.starts_with(b"<SAMI>")
}

/// An `AVBPrint` with a size limit: `len` counts what was asked for, `data` keeps what fits.
struct Buf {
    data: Vec<u8>,
    len: usize,
    limit: usize,
}

impl Default for Buf {
    fn default() -> Self {
        Self::with_limit(DECODER_BUFFER_BYTES)
    }
}

impl Buf {
    fn with_limit(limit: usize) -> Self {
        Self {
            data: Vec::new(),
            len: 0,
            limit,
        }
    }

    fn push(&mut self, byte: u8) {
        self.extend(&[byte]);
    }

    fn extend(&mut self, bytes: &[u8]) {
        let room = self.limit.saturating_sub(self.data.len());
        self.data
            .extend_from_slice(bytes.get(..bytes.len().min(room)).unwrap_or_default());
        self.len = self.len.saturating_add(bytes.len());
    }

    fn complete(&self) -> bool {
        self.len == self.data.len()
    }

    fn clear(&mut self) {
        self.data.clear();
        self.len = 0;
    }

    /// `rstrip_spaces_buf`.
    fn rstrip_spaces(&mut self) {
        if self.complete() {
            while self.data.last() == Some(&b' ') {
                self.data.pop();
                self.len = self.len.saturating_sub(1);
            }
        }
    }
}

/// `ff_smil_get_attr_ptr`: the position of the value of `attr` in a tag (the first word, the tag name, is skipped).
pub(super) fn attr_value(tag: &[u8], attr: &[u8]) -> Option<usize> {
    let mut pos = 0;
    let mut in_quotes = false;
    while at(tag, pos) != 0 {
        while at(tag, pos) != 0 {
            if !in_quotes && is_space(at(tag, pos)) {
                break;
            }
            in_quotes ^= at(tag, pos) == b'"';
            pos += 1;
        }
        while is_space(at(tag, pos)) {
            pos += 1;
        }
        let after = pos.saturating_add(attr.len());
        if starts_with_ci(tag.get(pos..).unwrap_or_default(), attr) && at(tag, after) == b'=' {
            return Some(
                after
                    .saturating_add(1)
                    .saturating_add(usize::from(at(tag, after.saturating_add(1)) == b'"')),
            );
        }
    }
    None
}

/// `strtol(.., 10)` on the bytes from `pos` (white space, sign, digits), saturating; 0 when nothing converts.
fn strtol10(bytes: &[u8], mut pos: usize) -> i64 {
    while is_space(at(bytes, pos)) {
        pos += 1;
    }
    let negative = at(bytes, pos) == b'-';
    if matches!(at(bytes, pos), b'-' | b'+') {
        pos += 1;
    }
    let mut value = 0_i128;
    while at(bytes, pos).is_ascii_digit() {
        value = value
            .saturating_mul(10)
            .saturating_add(i128::from(at(bytes, pos).saturating_sub(b'0')))
            .min(i128::from(i64::MAX) + 1);
        pos += 1;
    }
    let signed = if negative { -value } else { value };
    i64::try_from(signed.clamp(i128::from(i64::MIN), i128::from(i64::MAX))).unwrap_or(0)
}

/// The demuxer's text reader: skips a UTF-8 byte order mark. A NUL inside a chunk ends the chunk and is dropped; a NUL
/// where a chunk would start ends the file (`ff_smil_extract_next_text_chunk`).
fn demux_text(data: &[u8]) -> Result<&[u8], Malformed> {
    if data.len() as u64 > limits::MAX_PROBE_MEMORY_PER_FILE {
        return Err(Malformed::new(0, "SAMI file larger than the limit"));
    }
    if data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]) {
        return Err(Malformed::new(0, "UTF-16 SAMI file is not modelled"));
    }
    let data = data.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(data);
    Ok(data)
}

/// Reads a SAMI file like `sami_read_header`, and decodes every event like the SAMI decoder.
///
/// # Errors
///
/// [`Malformed`] for a file above the size limit, more events than the cue limit, a `Start` the demuxer refuses, and the
/// shapes listed in the module documentation.
pub fn parse(data: &[u8]) -> Result<SamiSubtitles, Malformed> {
    let data = demux_text(data)?;
    let mut pos = 0_usize;
    // The cached character of `ff_smil_extract_next_text_chunk`: 0 when there is none.
    let mut cached = 0_u8;
    let mut header = Vec::new();
    let mut chunk = Vec::new();
    let mut got_first_sync = false;
    let mut cues: Vec<SamiCue> = Vec::new();
    loop {
        let n = next_chunk(data, &mut pos, &mut cached, &mut chunk);
        if n == 0 || starts_with_ci(&chunk, b"</BODY") {
            break;
        }
        let is_sync = starts_with_ci(&chunk, b"<SYNC");
        got_first_sync |= is_sync;
        if !got_first_sync {
            header.extend_from_slice(&chunk);
        } else if is_sync {
            if cues.len() >= limits::MAX_SUBTITLE_CUES {
                return Err(Malformed::new(pos as u64, "more SAMI events than the limit"));
            }
            let start_ms = attr_value(&chunk, b"Start").map_or(0, |at_value| strtol10(&chunk, at_value));
            if start_ms <= i64::MIN / 2 || start_ms >= MAX_START_MS {
                return Err(Malformed::new(pos as u64, "SAMI Start value out of range"));
            }
            cues.push(SamiCue {
                start_ms,
                duration_ms: -1,
                text: std::mem::take(&mut chunk),
                ass_text: None,
            });
        } else if let Some(last) = cues.last_mut() {
            last.text.extend_from_slice(&chunk);
        }
        chunk.clear();
    }

    // `ff_subtitles_queue_finalize`: sort by start (ties keep file order), fill durations, drop repeats.
    cues.sort_by_key(|cue| cue.start_ms);
    for index in 0..cues.len().saturating_sub(1) {
        let next_start = cues.get(index.saturating_add(1)).map(|cue| cue.start_ms);
        if let (Some(next_start), Some(cue)) = (next_start, cues.get_mut(index)) {
            // Starts lie within ±`MAX_START_MS` and are sorted, so the distance fits and is never negative.
            let distance = next_start.checked_sub(cue.start_ms).filter(|d| *d >= 0);
            if let (Some(distance), true) = (distance, cue.duration_ms < 0) {
                cue.duration_ms = distance;
            }
        }
    }
    let mut kept: Vec<SamiCue> = Vec::with_capacity(cues.len());
    for cue in cues {
        let repeat = kept.last().is_some_and(|last| {
            last.start_ms == cue.start_ms && last.duration_ms == cue.duration_ms && last.text == cue.text
        });
        if !repeat {
            kept.push(cue);
        }
    }
    for cue in &mut kept {
        cue.ass_text = paragraph_to_ass(&cue.text)?;
    }
    Ok(SamiSubtitles { header, cues: kept })
}

/// `ff_smil_extract_next_text_chunk`: a tag (`<` to `>`) or the text up to the next `<`. Returns the number of characters
/// read, 0 at the end.
pub(super) fn next_chunk(data: &[u8], pos: &mut usize, cached: &mut u8, out: &mut Vec<u8>) -> usize {
    let read = |pos: &mut usize| {
        let byte = data.get(*pos).copied().unwrap_or(0);
        *pos = pos.saturating_add(1).min(data.len().saturating_add(1));
        byte
    };
    if *cached == 0 {
        *cached = read(pos);
    }
    if *cached == 0 {
        return 0;
    }
    let end = if *cached == b'<' { b'>' } else { b'<' };
    let mut count = 0_usize;
    loop {
        out.push(*cached);
        *cached = read(pos);
        count = count.saturating_add(1);
        if *cached == end || *cached == 0 {
            break;
        }
    }
    if end == b'>' {
        out.push(b'>');
        *cached = 0;
    }
    count
}

/// `sami_paragraph_to_ass`: `Ok(None)` when the decoder fails on the event.
fn paragraph_to_ass(src: &[u8]) -> Result<Option<Vec<u8>>, Malformed> {
    let mut source = Buf::default();
    let mut content = Buf::default();
    let mut p = 0_usize;
    while let Some(found) = stristr(src, p, b"<P") {
        p = found;
        if at(src, p + 2) != b'>' && !is_space(at(src, p + 2)) {
            // Not a paragraph: `<PRE>` and the like.
            p += 1;
            continue;
        }
        if content.len > 0 {
            content.extend(b"\\N");
        }
        let Some(close) = src.get(p..).and_then(|rest| rest.iter().position(|b| *b == b'>')) else {
            break;
        };
        let tag = src.get(p..p + close).unwrap_or_default();
        p = p + close + 1;
        let is_source = stristr(tag, 0, b"ID=Source").is_some() || stristr(tag, 0, b"ID=\"Source\"").is_some();
        if is_source {
            source.clear();
        }
        while is_space(at(src, p)) {
            p += 1;
        }
        if src.get(p..).is_some_and(|rest| rest.starts_with(b"&nbsp;")) {
            return Ok(None);
        }
        let dst = if is_source { &mut source } else { &mut content };
        let mut prev_is_space = false;
        while at(src, p) != 0 {
            if at(src, p) == b'<'
                && starts_with_ci(src.get(p..).unwrap_or_default(), b"<P")
                && (at(src, p + 2) == b'>' || is_space(at(src, p + 2)))
            {
                break;
            }
            if starts_with_ci(src.get(p..).unwrap_or_default(), b"<BR") {
                dst.extend(b"\\N");
                p += 1;
                while at(src, p) != 0 && at(src, p) != b'>' {
                    p += 1;
                }
                if at(src, p) == 0 {
                    break;
                }
                p += 1;
                continue;
            }
            let byte = at(src, p);
            if !is_space(byte) {
                dst.push(byte);
            } else if !prev_is_space {
                dst.push(b' ');
            }
            prev_is_space = is_space(byte);
            p += 1;
        }
    }
    let mut full = Buf::default();
    if source.len > 0 {
        let Some(encoded) = html_to_ass(&source.data)? else {
            return Ok(None);
        };
        full.extend(b"{\\i1}");
        full.extend(&encoded);
        full.extend(b"{\\i0}\\N");
    }
    let Some(encoded) = html_to_ass(&content.data)? else {
        return Ok(None);
    };
    full.extend(&encoded);
    Ok(Some(full.data))
}

/// One level of the font tag stack.
#[derive(Clone, Default)]
struct FontTag {
    face: Vec<u8>,
    size: u32,
    color: u32,
}

/// `scanbraces`: `{\an` + one digit + `}`.
fn scanbraces(input: &[u8], pos: usize) -> i32 {
    i32::from(
        input.get(pos..).is_some_and(|rest| rest.starts_with(b"{\\an"))
            && at(input, pos + 4).is_ascii_digit()
            && at(input, pos + 5) == b'}',
    )
}

/// `handle_open_brace`: `{\xxx}` and MicroDVD-like `{Y:xxx}` are dropped (except `{\an<digit>}` once); the rest is text.
fn handle_open_brace(dst: &mut Buf, input: &[u8], pos: &mut usize, an: &mut i32, closing_brace_missing: &mut bool) {
    let here = *pos;
    *an += scanbraces(input, here);
    if !*closing_brace_missing {
        let next = at(input, here + 1);
        if (*an != 1 && next == b'\\') || (next != 0 && b"CcFfoPSsYy".contains(&next) && at(input, here + 2) == b':') {
            if let Some(offset) = input
                .get(here + 2..)
                .and_then(|rest| rest.iter().position(|b| *b == b'}'))
            {
                *pos = here + 2 + offset;
                return;
            }
            *closing_brace_missing = true;
        }
    }
    dst.push(b'{');
}

/// `scantag`: the bytes up to the next `>` (at most 127, no `<` or NUL before it) and the length with the `>`.
fn scantag(input: &[u8], start: usize) -> Option<(&[u8], usize)> {
    for len in 0..MAX_TAG_BYTES {
        match at(input, start + len) {
            0 | b'<' => return None,
            b'>' => return Some((input.get(start..start + len)?, len + 1)),
            _ => {}
        }
    }
    None
}

/// `sscanf(param, "%u")`: white space, sign, digits; the low 32 bits of `strtoul`.
fn scan_unsigned(bytes: &[u8]) -> Option<u32> {
    let mut pos = 0;
    while is_space(at(bytes, pos)) {
        pos += 1;
    }
    let negative = at(bytes, pos) == b'-';
    if matches!(at(bytes, pos), b'-' | b'+') {
        pos += 1;
    }
    let digits = pos;
    let mut value = 0_u64;
    while at(bytes, pos).is_ascii_digit() {
        value = value
            .saturating_mul(10)
            .saturating_add(u64::from(at(bytes, pos).saturating_sub(b'0')));
        pos += 1;
    }
    if pos == digits {
        return None;
    }
    let value = if negative { value.wrapping_neg() } else { value };
    u32::try_from(value & 0xFFFF_FFFF).ok()
}

/// `strtoul(.., 16)` over the whole of `text`: the value (low 32 bits) when every byte is used.
fn strtoul16_all(text: &[u8]) -> Option<u32> {
    let mut pos = 0;
    while is_space(at(text, pos)) {
        pos += 1;
    }
    let negative = at(text, pos) == b'-';
    if matches!(at(text, pos), b'-' | b'+') {
        pos += 1;
    }
    if at(text, pos) == b'0' && matches!(at(text, pos + 1), b'x' | b'X') && at(text, pos + 2).is_ascii_hexdigit() {
        pos += 2;
    }
    let digits = pos;
    let mut value = 0_u64;
    while at(text, pos).is_ascii_hexdigit() {
        let digit = char::from(at(text, pos)).to_digit(16).unwrap_or(0);
        value = value.saturating_mul(16).saturating_add(u64::from(digit));
        pos += 1;
    }
    if pos == digits {
        // Nothing converted: `tail` is the start of the text, so only an empty text passes the check.
        return text.is_empty().then_some(0);
    }
    if pos != text.len() {
        return None;
    }
    let value = if negative { value.wrapping_neg() } else { value };
    u32::try_from(value & 0xFFFF_FFFF).ok()
}

/// `html_color_parse` with `av_parse_color`: the colour as `red | green << 8 | blue << 16`, `Ok(None)` when FFmpeg
/// rejects it.
fn html_color(param: &[u8]) -> Result<Option<u32>, Malformed> {
    let sharps = param.iter().take_while(|b| **b == b'#').count();
    let text = param.get(sharps.saturating_sub(1)..).unwrap_or_default();
    let len = text
        .iter()
        .position(|b| matches!(*b, b'"' | b' ' | b'>'))
        .unwrap_or(text.len());
    let text = text.get(..len).unwrap_or_default();
    let hex_offset = if text.first() == Some(&b'#') {
        1
    } else if text.starts_with(b"0x") {
        2
    } else {
        0
    };
    let body = text.get(hex_offset.min(text.len())..).unwrap_or_default();
    let body = body.get(..body.len().min(MAX_COLOR_BYTES)).unwrap_or_default();
    let (name, alpha) = match body.iter().position(|b| *b == b'@') {
        Some(at_sign) => (body.get(..at_sign).unwrap_or_default(), true),
        None => (body, false),
    };
    if name.eq_ignore_ascii_case(b"random") || name.eq_ignore_ascii_case(b"bikeshed") {
        return Err(Malformed::new(0, "random font colour is not modelled"));
    }
    let rgb = if hex_offset != 0 || name.iter().all(u8::is_ascii_hexdigit) {
        let Some(mut rgba) = strtoul16_all(name) else {
            return Ok(None);
        };
        if name.len() != 6 && name.len() != 8 {
            return Ok(None);
        }
        if name.len() == 8 {
            rgba >>= 8;
        }
        [(rgba >> 16) & 0xFF, (rgba >> 8) & 0xFF, rgba & 0xFF]
    } else {
        match COLORS
            .iter()
            .find(|(known, _)| known.as_bytes().eq_ignore_ascii_case(name))
        {
            Some((_, rgb)) => rgb.map(u32::from),
            None => return Ok(None),
        }
    };
    if alpha {
        return Err(Malformed::new(0, "font colour with an alpha suffix is not modelled"));
    }
    Ok(Some(rgb[0] | rgb[1] << 8 | rgb[2] << 16))
}

/// `ff_htmlmarkup_to_ass` for SAMI (`libavcodec/samidec.c`): `Ok(None)` when the result outgrows 2047 bytes.
fn html_to_ass(input: &[u8]) -> Result<Option<Vec<u8>>, Malformed> {
    html_to_ass_with_limit(input, DECODER_BUFFER_BYTES)
}

/// `ff_htmlmarkup_to_ass` for SubRip (`libavcodec/srtdec.c:78` passes `AV_BPRINT_SIZE_UNLIMITED` to
/// `libavcodec/htmlsubtitles.c`), bounded by `limits::MAX_PROBE_MEMORY_PER_FILE` so no single cue allocates without bound.
pub(crate) fn html_to_ass_for_srt(input: &[u8]) -> Result<Option<Vec<u8>>, Malformed> {
    let limit = usize::try_from(limits::MAX_PROBE_MEMORY_PER_FILE).unwrap_or(usize::MAX);
    html_to_ass_with_limit(input, limit)
}

fn html_to_ass_with_limit(input: &[u8], limit: usize) -> Result<Option<Vec<u8>>, Malformed> {
    let mut dst = Buf::with_limit(limit);
    let mut stack: [FontTag; FONT_STACK] = std::array::from_fn(|_| FontTag::default());
    let (mut sptr, mut line_start, mut an, mut end, mut closing_brace_missing) = (0_usize, true, 0_i32, false, false);
    let mut pos = 0_usize;
    while !end && at(input, pos) != 0 {
        match at(input, pos) {
            b'\r' => {}
            b'\n' => {
                if line_start {
                    end = true;
                } else {
                    dst.rstrip_spaces();
                    dst.extend(b"\\N");
                    line_start = true;
                }
            }
            b' ' => {
                if !line_start {
                    dst.push(b' ');
                }
            }
            b'{' => handle_open_brace(&mut dst, input, &mut pos, &mut an, &mut closing_brace_missing),
            b'<' => markup_tag(&mut dst, input, &mut pos, &mut stack, &mut sptr)?,
            other => dst.push(other),
        }
        if !matches!(at(input, pos), b' ' | b'\r' | b'\n') {
            line_start = false;
        }
        pos += 1;
    }
    if !dst.complete() {
        return Ok(None);
    }
    while dst.data.ends_with(b"\\N") {
        dst.data.truncate(dst.data.len() - 2);
        dst.len = dst.len.saturating_sub(2);
    }
    dst.rstrip_spaces();
    Ok(Some(dst.data))
}

/// The `<` case of `ff_htmlmarkup_to_ass`; `pos` ends on the last byte used.
fn markup_tag(
    dst: &mut Buf,
    input: &[u8],
    pos: &mut usize,
    stack: &mut [FontTag; FONT_STACK],
    sptr: &mut usize,
) -> Result<(), Malformed> {
    // "<<" are likely latin guillemets or a style effect.
    let mut likely_a_tag = true;
    while at(input, *pos + 1) == b'<' {
        dst.push(b'<');
        likely_a_tag = false;
        *pos += 1;
    }
    let tag_close = at(input, *pos + 1) == b'/';
    if tag_close {
        likely_a_tag = true;
    }
    let Some((buffer, len)) = scantag(input, *pos + usize::from(tag_close) + 1) else {
        dst.push(b'<');
        return Ok(());
    };
    let skip = len + usize::from(tag_close);
    let leading = buffer.iter().take_while(|b| **b == b' ').count();
    if leading > 0 {
        likely_a_tag = false;
    }
    let from_name = buffer.get(leading..).unwrap_or_default();
    let (tagname, param) = match from_name.iter().position(|b| *b == b' ') {
        Some(space) => (from_name.get(..space).unwrap_or_default(), from_name.get(space + 1..)),
        None => (from_name, None),
    };
    if !tagname
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'/'))
    {
        likely_a_tag = false;
    }
    if tagname.eq_ignore_ascii_case(b"font") {
        if tag_close && *sptr > 0 {
            let current = stack.get(*sptr).cloned().unwrap_or_default();
            *sptr -= 1;
            let last = stack.get(*sptr).cloned().unwrap_or_default();
            if current.size != 0 {
                if last.size == 0 {
                    dst.extend(b"{\\fs}");
                } else if last.size != current.size {
                    dst.extend(format!("{{\\fs{}}}", i32::from_ne_bytes(last.size.to_ne_bytes())).as_bytes());
                }
            }
            if current.color & 0xFF00_0000 != 0 {
                if last.color & 0xFF00_0000 == 0 {
                    dst.extend(b"{\\c}");
                } else if last.color != current.color {
                    dst.extend(format!("{{\\c&H{:X}&}}", last.color & 0x00FF_FFFF).as_bytes());
                }
            }
            if !current.face.is_empty() {
                if last.face.is_empty() {
                    dst.extend(b"{\\fn}");
                } else if last.face != current.face {
                    dst.extend(b"{\\fn");
                    dst.extend(&last.face);
                    dst.push(b'}');
                }
            }
        } else if !tag_close && *sptr < FONT_STACK - 1 {
            let mut new_tag = stack.get(*sptr).cloned().unwrap_or_default();
            *sptr += 1;
            font_params(dst, &mut new_tag, param)?;
            if let Some(slot) = stack.get_mut(*sptr) {
                *slot = new_tag;
            }
        }
        *pos += skip;
    } else if tagname.len() == 1 && b"bisu".contains(&tagname.first().map_or(0, u8::to_ascii_lowercase)) {
        let letter = char::from(tagname.first().map_or(b'b', u8::to_ascii_lowercase));
        dst.extend(format!("{{\\{letter}{}}}", u8::from(!tag_close)).as_bytes());
        *pos += skip;
    } else if starts_with_ci(tagname, b"br") && (tagname.len() == 2 || tagname.get(2..) == Some(b"/".as_slice())) {
        dst.extend(b"\\N");
        *pos += skip;
    } else if likely_a_tag {
        *pos += skip;
    } else {
        dst.push(b'<');
    }
    Ok(())
}

/// The attribute loop of an opening `<font>` tag: `size=`, `color=` and `face=`.
fn font_params(dst: &mut Buf, tag: &mut FontTag, param: Option<&[u8]>) -> Result<(), Malformed> {
    let Some(param) = param else { return Ok(()) };
    let mut pos = 0_usize;
    loop {
        let rest = param.get(pos..).unwrap_or_default();
        if starts_with_ci(rest, b"size=") {
            let value = rest.get(5 + usize::from(at(rest, 5) == b'"')..).unwrap_or_default();
            if let Some(size) = scan_unsigned(value) {
                tag.size = size;
                dst.extend(format!("{{\\fs{size}}}").as_bytes());
            }
        } else if starts_with_ci(rest, b"color=") {
            let value = rest.get(6 + usize::from(at(rest, 6) == b'"')..).unwrap_or_default();
            if let Some(color) = html_color(value)? {
                tag.color = 0xFF00_0000 | color;
                dst.extend(format!("{{\\c&H{:X}&}}", tag.color & 0x00FF_FFFF).as_bytes());
            }
        } else if starts_with_ci(rest, b"face=") {
            let quote = at(rest, 5) == b'"';
            let value = rest.get(5 + usize::from(quote)..).unwrap_or_default();
            let delimiter = if quote { b'"' } else { b' ' };
            let len = value.iter().position(|b| *b == delimiter).unwrap_or(value.len());
            tag.face = value.get(..len.min(MAX_FACE_BYTES)).unwrap_or_default().to_vec();
            dst.extend(b"{\\fn");
            dst.extend(&tag.face);
            dst.push(b'}');
            // `param += len` moves past the name before the search for the next space.
            pos = pos.saturating_add(5 + usize::from(quote)).saturating_add(len);
        }
        // `param = strchr(param, ' ')` then `param++`.
        let rest = param.get(pos..).unwrap_or_default();
        match rest.iter().position(|b| *b == b' ') {
            Some(space) => pos = pos.saturating_add(space + 1),
            None => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ass(src: &str) -> String {
        let text = paragraph_to_ass(src.as_bytes()).expect("modelled").unwrap_or_default();
        String::from_utf8_lossy(&text).into_owned()
    }

    #[test]
    fn probe_wants_sami_at_the_start() {
        assert!(probe(b"<SAMI>\n"));
        assert!(probe(b"\xEF\xBB\xBF<SAMI>"));
        assert!(!probe(b"<sami>"));
        assert!(!probe(b" <SAMI>"));
    }

    #[test]
    fn header_syncs_and_durations_are_read() {
        let data = b"<SAMI><HEAD><TITLE>t</TITLE></HEAD><BODY>\n<SYNC Start=1000><P Class=EN>Hello<BR>World\n<SYNC Start=3000><P Class=EN>&nbsp;\n</BODY></SAMI>";
        let parsed = parse(data).expect("readable");
        assert_eq!(parsed.header, b"<SAMI><HEAD><TITLE>t</TITLE></HEAD><BODY>\n");
        let starts: Vec<(i64, i64)> = parsed.cues.iter().map(|c| (c.start_ms, c.duration_ms)).collect();
        assert_eq!(starts, [(1000, 2000), (3000, -1)]);
        assert_eq!(
            parsed.cues.first().and_then(|c| c.ass_text.clone()),
            Some(b"Hello\\NWorld".to_vec())
        );
        assert_eq!(parsed.cues.get(1).map(|c| c.ass_text.clone()), Some(None));
    }

    #[test]
    fn paragraphs_join_and_the_source_paragraph_is_italic_first() {
        assert_eq!(ass("<SYNC Start=0><P Class=EN>One<P Class=KR>Two"), "One\\NTwo");
        assert_eq!(ass("<SYNC Start=0><P ID=Source>Bob<P>Hi"), "{\\i1}Bob{\\i0}\\NHi");
        assert_eq!(ass("<SYNC Start=0><PRE>x</PRE><P>y"), "y");
    }

    #[test]
    fn markup_becomes_ass_overrides() {
        assert_eq!(
            ass("<P><b>bold</b> <i>it</i> <u>u</u>"),
            "{\\b1}bold{\\b0} {\\i1}it{\\i0} {\\u1}u{\\u0}"
        );
        assert_eq!(
            ass("<P><font color=\"red\" size=20 face=\"Arial\">x</font> y"),
            "{\\c&HFF&}{\\fs20}{\\fnArial}x{\\fs}{\\c}{\\fn} y"
        );
        assert_eq!(ass("<P>a<unknown>b</unknown>c"), "abc");
        assert_eq!(ass("<P>1 << 2 < 3"), "1 << 2 < 3");
    }

    #[test]
    fn utf16_and_a_random_colour_are_refused() {
        assert!(parse(b"\xFF\xFE<\0S\0").is_err());
        assert!(parse(b"<SAMI><SYNC Start=1><P><font color=random>x").is_err());
    }

    #[test]
    fn a_start_beyond_the_limit_is_refused() {
        assert!(parse(b"<SYNC Start=9223372036854775807><P>x").is_err());
    }

    #[test]
    fn long_text_outgrowing_the_buffer_fails_the_event() {
        let mut data = b"<SYNC Start=0><P>".to_vec();
        data.extend(std::iter::repeat_n(b'x', 3000));
        let parsed = parse(&data).expect("readable");
        assert_eq!(parsed.cues.first().map(|c| c.ass_text.is_some()), Some(true));
        assert_eq!(
            parsed.cues.first().and_then(|c| c.ass_text.as_ref()).map(Vec::len),
            Some(DECODER_BUFFER_BYTES)
        );
    }

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = probe(&data);
            let _ = parse(&data);
        }

        #[test]
        fn markup_soup_never_panics_and_stays_bounded(text in "[<>/{}:\\\\a-zA-Z0-9 =\"#&;]{0,600}") {
            if let Ok(Some(out)) = paragraph_to_ass(format!("<P>{text}").as_bytes()) {
                prop_assert!(out.len() <= DECODER_BUFFER_BYTES);
            }
        }
    }
}
