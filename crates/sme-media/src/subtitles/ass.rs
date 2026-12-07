// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2010  Aurelien Jacobs <aurel@gnuage.org>
// Copyright (c) 2014 Aman Gupta <ffmpeg@tmm1.net>
// Copyright (c) Stratos Contributors. Modified: ported to Rust, no sscanf, bounded loops, 2026-10-23, 2026-11-16.
// Derived from: ffmpeg/libavcodec/ass_split.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/webvttenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/srtenc.c @ 1041abdc962f

//! Advanced SubStation Alpha (`.ass`, `.ssa`): the script reader ([`parse_ass`]: `[V4+ Styles]` and `[Events]` with their
//! `Format:` lines), the strict style parser ([`parse_srt_styles`]: `[V4+ Styles]` and `[V4 Styles]` as `ff_ass_split`
//! reads them), and the conversions of an event's text to WebVTT ([`webvtt_text`]) and SubRip ([`subrip_text`]) markup.
//! `\N` and `\n` are line breaks, `{\i1}`/`{\b1}`/`{\u1}` (and `{\s1}` for SubRip) and their `0` / bare forms open and
//! close tags (a close also closes tags opened inside it); for SubRip, font face/size/color (`<font>`), `{\anN}`, `\aN`,
//! and style fields also match `libavcodec/srtenc.c` and `libavcodec/ass_split.c`.

use super::{Cue, Lines, MAX_ASS_STYLES, MAX_CUE_TIME_MS, Subtitles, millis, number, text_of, trim};
use crate::limits::{MAX_PROBE_MEMORY_PER_FILE, MAX_SUBTITLE_CUES};
use crate::malformed::Malformed;
use std::collections::HashMap;

/// Tags the conversion keeps open at once; the reference stops remembering beyond 64 (the tags are still written).
const TAG_STACK_SIZE: usize = 64;
/// Longest style name after `\r` or font face after `\fn` that the reference reads.
const MAX_RESET_NAME: usize = 127;
/// `ASS_DEFAULT_FONT` (`libavcodec/ass.h:35`).
const ASS_DEFAULT_FONT: &str = "Arial";
/// `ASS_DEFAULT_FONT_SIZE` (`libavcodec/ass.h:36`).
const ASS_DEFAULT_FONT_SIZE: i32 = 16;
/// `ASS_DEFAULT_COLOR` (`libavcodec/ass.h:37`).
const ASS_DEFAULT_COLOR: u32 = 0x00FF_FFFF;
/// `ASS_DEFAULT_ALIGNMENT` (`libavcodec/ass.h:42`).
const ASS_DEFAULT_ALIGNMENT: i32 = 2;
/// The field layout of `[Events]` when the script has no `Format:` line (ASS v4+).
const DEFAULT_EVENT_FORMAT: [&str; 10] = [
    "layer", "start", "end", "style", "name", "marginl", "marginr", "marginv", "effect", "text",
];

trait NamedStyle {
    fn style_name(&self) -> &str;
}

/// A style of the script, with the three flags the WebVTT conversion looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssStyle {
    /// The style name.
    pub name: String,
    /// `Bold` is set (the field is `-1` or `1`).
    pub bold: bool,
    /// `Italic` is set.
    pub italic: bool,
    /// `Underline` is set.
    pub underline: bool,
}

impl NamedStyle for AssStyle {
    fn style_name(&self) -> &str {
        &self.name
    }
}

/// Full style fields read by `ff_ass_split` (`libavcodec/ass_split.c:69-127`) that `srt_style_apply`
/// (`libavcodec/srtenc.c:93-129`) inspects when encoding SubRip output.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SrtStyle {
    /// `Name` (`ASS_STR`, empty if omitted).
    pub name: String,
    /// `Fontname` (`ASS_STR`, `None` if omitted).
    pub font_name: Option<String>,
    /// `Fontsize` (`ASS_INT`, `0` if omitted or unparsed).
    pub font_size: i32,
    /// `PrimaryColour` (`ASS_COLOR`, `0` if omitted or unparsed).
    pub primary_color: u32,
    /// `Bold` (`ASS_INT != 0`).
    pub bold: bool,
    /// `Italic` (`ASS_INT != 0`).
    pub italic: bool,
    /// `Underline` (`ASS_INT != 0`, `[V4+ Styles]` only).
    pub underline: bool,
    /// `Alignment` (`ASS_INT` in `[V4+ Styles]`, converted via `convert_alignment` in `[V4 Styles]`).
    pub alignment: i32,
}

impl NamedStyle for SrtStyle {
    fn style_name(&self) -> &str {
        &self.name
    }
}

/// One `Dialogue:` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssEvent {
    /// The layer (0 when the field is absent or not a number).
    pub layer: u32,
    /// Start time in milliseconds (the script has centiseconds).
    pub start_ms: u64,
    /// End time in milliseconds.
    pub end_ms: u64,
    /// The style name as written (may be empty).
    pub style: String,
    /// The text as written: override blocks and `\N` included.
    pub text: String,
}

/// A read ASS script.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssFile {
    /// The styles, in script order.
    pub styles: Vec<AssStyle>,
    /// The events, in script order (not sorted).
    pub events: Vec<AssEvent>,
    /// What had to be skipped, as for the other subtitle readers.
    pub warnings: Vec<super::Warning>,
}

/// Parses `H:MM:SS.cc`: hours 1 to 6 digits, minutes and seconds 1 or 2 digits, and the digits after the dot as
/// centiseconds (`.5` is 5 cs), as the reference reads them.
fn time(bytes: &[u8]) -> Option<u64> {
    let bytes = trim(bytes);
    let dot = bytes.iter().rposition(|&b| b == b'.')?;
    let (clock, fraction) = bytes.split_at_checked(dot)?;
    let parts: Vec<&[u8]> = clock.split(|&b| b == b':').collect();
    let &[hours, minutes, seconds] = parts.as_slice() else {
        return None;
    };
    // `fraction` starts with the dot.
    let centiseconds = number(fraction.get(1..)?, 1, 3)?;
    millis(
        number(hours, 1, 6)?,
        number(minutes, 1, 2)?,
        number(seconds, 1, 2)?,
        centiseconds.checked_mul(10)?,
    )
}

/// Splits a `Format:` value into lower-case field names.
fn format_fields(value: &str) -> Vec<String> {
    value.split(',').map(|f| f.trim().to_ascii_lowercase()).collect()
}

fn flag(value: &str) -> bool {
    value.trim().parse::<i32>().is_ok_and(|v| v != 0)
}

/// Reads an ASS script.
///
/// Fails with [`Malformed`] for a line above the limit (case `A03`), a file above the memory limit or more events than
/// the limit. A script without `[Events]` has no events (case `A01`, a warning); a `Dialogue:` line with fewer fields than
/// its `Format:` (case `A02`), a time that does not read, an end before the start or a time beyond [`MAX_CUE_TIME_MS`] is
/// dropped with a warning.
pub fn parse_ass(data: &[u8]) -> Result<AssFile, Malformed> {
    let mut file = AssFile::default();
    let mut warnings = Subtitles::default();
    let mut lossy = false;
    let mut section = String::new();
    let mut seen_events = false;
    let mut style_format = vec![
        "name".to_owned(),
        "bold".to_owned(),
        "italic".to_owned(),
        "underline".to_owned(),
    ];
    let mut event_format: Vec<String> = DEFAULT_EVENT_FORMAT.iter().map(|s| (*s).to_owned()).collect();

    for line in Lines::new(data)? {
        let line = line?;
        let raw = text_of(line.bytes, &mut lossy);
        let text = raw.trim_matches([' ', '\t']);
        if text.is_empty() || text.starts_with(';') {
            continue;
        }
        if text.starts_with('[') && text.ends_with(']') {
            section = text.to_ascii_lowercase();
            seen_events |= section == "[events]";
            continue;
        }
        // Keep trailing whitespace on Dialogue lines intact (`ass_split.c:325`).
        let Some((key, value)) = raw.split_once(':') else {
            continue;
        };
        let value = value.trim_start();
        match (section.as_str(), key.trim().to_ascii_lowercase().as_str()) {
            ("[v4+ styles]" | "[v4 styles]", "format") => style_format = format_fields(value),
            ("[v4+ styles]" | "[v4 styles]", "style") => {
                let fields: Vec<&str> = value.split(',').collect();
                let get = |name: &str| {
                    style_format
                        .iter()
                        .position(|f| f == name)
                        .and_then(|i| fields.get(i).copied())
                };
                if file.styles.len() >= super::MAX_ASS_STYLES {
                    return Err(Malformed::new(line.offset, "more styles than the limit"));
                }
                match get("name") {
                    Some(name) => file.styles.push(AssStyle {
                        name: name.trim_start_matches(' ').to_owned(),
                        bold: get("bold").is_some_and(flag),
                        italic: get("italic").is_some_and(flag),
                        underline: get("underline").is_some_and(flag),
                    }),
                    None => warnings.warn(line.number, "style line without a name; skipped"),
                }
            }
            ("[events]", "format") => event_format = format_fields(value),
            ("[events]", "dialogue") => {
                if file.events.len() >= MAX_SUBTITLE_CUES {
                    return Err(Malformed::new(line.offset, "more cues than the limit"));
                }
                // The text is the last field and may hold commas: split at most `fields - 1` times.
                let fields: Vec<&str> = value.splitn(event_format.len(), ',').collect();
                if fields.len() < event_format.len() {
                    warnings.warn(line.number, "dialogue line with too few fields; skipped");
                    continue;
                }
                let get = |name: &str| {
                    event_format
                        .iter()
                        .position(|f| f == name)
                        .and_then(|i| fields.get(i).copied())
                };
                let (Some(start), Some(end), Some(body)) = (get("start"), get("end"), get("text")) else {
                    warnings.warn(line.number, "events format without start, end and text; skipped");
                    continue;
                };
                let (Some(start_ms), Some(end_ms)) = (time(start.as_bytes()), time(end.as_bytes())) else {
                    warnings.warn(line.number, "time did not read; event dropped");
                    continue;
                };
                if end_ms < start_ms {
                    warnings.warn(line.number, "event ends before it starts; dropped");
                } else if end_ms > MAX_CUE_TIME_MS || start_ms > MAX_CUE_TIME_MS {
                    warnings.warn(line.number, "event time beyond the limit; dropped");
                } else {
                    file.events.push(AssEvent {
                        layer: get("layer").and_then(|l| l.trim().parse().ok()).unwrap_or(0),
                        start_ms,
                        end_ms,
                        // `ass_split_dialog` (`libavcodec/ass_split.c:235, 457`): skips leading spaces, not tabs.
                        style: get("style").unwrap_or_default().trim_start_matches(' ').to_owned(),
                        // The reference skips the spaces (not tabs) in front of the text.
                        text: body.trim_start_matches(' ').to_owned(),
                    });
                }
            }
            _ => {}
        }
    }
    if !seen_events {
        warnings.warn(0, "no [Events] section");
    }
    if lossy {
        warnings.warn(0, "invalid UTF-8 replaced");
    }
    file.warnings = warnings.warnings;
    Ok(file)
}

/// Lookup index for styles by name (`ff_ass_style_get`, `libavcodec/ass_split.c:578-589`): an empty name means
/// `Default`, and the first style with each name wins in constant time.
struct StyleIndex<'a, T>(HashMap<&'a str, &'a T>);

impl<'a, T: NamedStyle> StyleIndex<'a, T> {
    fn new(styles: &'a [T]) -> Self {
        let mut map = HashMap::with_capacity(styles.len());
        for style in styles {
            map.entry(style.style_name()).or_insert(style);
        }
        Self(map)
    }

    fn get(&self, name: &str) -> Option<&'a T> {
        let name = if name.is_empty() { "Default" } else { name };
        self.0.get(name).copied()
    }
}

/// Tag stack writer shared by WebVTT (`webvttenc.c`) and SubRip (`srtenc.c`: `srt_stack_push_pop`,
/// `srt_style_apply`, `libavcodec/srtenc.c:52-129`).
struct Writer {
    out: String,
    stack: Vec<u8>,
    alignment_applied: bool,
}

impl Writer {
    fn new(capacity: usize) -> Self {
        Self {
            out: String::with_capacity(capacity),
            stack: Vec::new(),
            alignment_applied: false,
        }
    }

    /// Closes tags from the top down to and including the last open `tag`; `None` closes all (`srt_stack_push_pop`,
    /// `srt_close_tag`). A tag that is not open closes nothing.
    fn close(&mut self, tag: Option<u8>) {
        let keep = match tag {
            None => 0,
            Some(t) => match self.stack.iter().rposition(|&s| s == t) {
                Some(at) => at,
                None => return,
            },
        };
        while self.stack.len() > keep {
            if let Some(top) = self.stack.pop() {
                if top == b'f' {
                    self.out.push_str("</font>");
                } else {
                    self.out.push_str("</");
                    self.out.push(char::from(top));
                    self.out.push('>');
                }
            }
        }
    }

    fn push_tag(&mut self, tag: u8) {
        if self.stack.len() < TAG_STACK_SIZE {
            self.stack.push(tag);
        }
    }

    fn open(&mut self, tag: u8) {
        self.out.push('<');
        self.out.push(char::from(tag));
        self.out.push('>');
        self.push_tag(tag);
    }

    fn apply_vtt_style(&mut self, style: Option<&AssStyle>) {
        if let Some(style) = style {
            for (set, tag) in [(style.bold, b'b'), (style.italic, b'i'), (style.underline, b'u')] {
                if set {
                    self.open(tag);
                }
            }
        }
    }

    /// `srt_style_apply` (`libavcodec/srtenc.c:93-129`).
    fn apply_srt_style(&mut self, style: Option<&SrtStyle>) {
        let Some(st) = style else { return };
        let c = st.primary_color & 0x00FF_FFFF;
        let has_font_name = st.font_name.as_deref().is_some_and(|n| n != ASS_DEFAULT_FONT);
        if has_font_name || st.font_size != ASS_DEFAULT_FONT_SIZE || c != ASS_DEFAULT_COLOR {
            self.out.push_str("<font");
            if let Some(name) = st.font_name.as_deref().filter(|&n| n != ASS_DEFAULT_FONT) {
                self.out.push_str(" face=\"");
                self.out.push_str(name);
                self.out.push('"');
            }
            if st.font_size != ASS_DEFAULT_FONT_SIZE {
                self.out.push_str(&format!(" size=\"{}\"", st.font_size));
            }
            if c != ASS_DEFAULT_COLOR {
                self.out.push_str(&format!(" color=\"#{:06x}\"", ass_bgr_to_rgb(c)));
            }
            self.out.push('>');
            self.push_tag(b'f');
        }
        for (set, tag) in [(st.bold, b'b'), (st.italic, b'i'), (st.underline, b'u')] {
            if set {
                self.open(tag);
            }
        }
        if st.alignment != ASS_DEFAULT_ALIGNMENT {
            self.out.push_str(&format!("{{\\an{}}}", st.alignment));
            self.alignment_applied = true;
        }
    }
}

/// Converts ASS `0xBBGGRR` color integer to SubRip `#rrggbb` (`srtenc.c:108, 165`).
fn ass_bgr_to_rgb(c: u32) -> u32 {
    ((c & 0xFF_0000) >> 16) | (c & 0xFF00) | ((c & 0xFF) << 16)
}

#[derive(Clone, Copy)]
enum SrtStyleCol {
    Name,
    Fontname,
    Fontsize,
    PrimaryColour,
    Bold,
    Italic,
    Underline,
    Alignment,
    Ignored,
}

const DEFAULT_V4PLUS_STYLE_COLS: [SrtStyleCol; 23] = [
    SrtStyleCol::Name,
    SrtStyleCol::Fontname,
    SrtStyleCol::Fontsize,
    SrtStyleCol::PrimaryColour,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Bold,
    SrtStyleCol::Italic,
    SrtStyleCol::Underline,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Alignment,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
];

const DEFAULT_V4_STYLE_COLS: [SrtStyleCol; 18] = [
    SrtStyleCol::Name,
    SrtStyleCol::Fontname,
    SrtStyleCol::Fontsize,
    SrtStyleCol::PrimaryColour,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Bold,
    SrtStyleCol::Italic,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Alignment,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
    SrtStyleCol::Ignored,
];

fn map_style_col(field: &str, v4_plus: bool) -> Option<SrtStyleCol> {
    match field {
        "Name" => Some(SrtStyleCol::Name),
        "Fontname" => Some(SrtStyleCol::Fontname),
        "Fontsize" => Some(SrtStyleCol::Fontsize),
        "PrimaryColour" => Some(SrtStyleCol::PrimaryColour),
        "Bold" => Some(SrtStyleCol::Bold),
        "Italic" => Some(SrtStyleCol::Italic),
        "Underline" if v4_plus => Some(SrtStyleCol::Underline),
        "Alignment" => Some(SrtStyleCol::Alignment),
        "SecondaryColour" | "OutlineColour" | "BackColour" | "ScaleX" | "ScaleY" | "Spacing" | "Angle"
        | "BorderStyle" | "Outline" | "Shadow" | "MarginL" | "MarginR" | "MarginV" | "Encoding" => {
            Some(SrtStyleCol::Ignored)
        }
        "StrikeOut" if v4_plus => Some(SrtStyleCol::Ignored),
        "TertiaryColour" | "AlphaLevel" if !v4_plus => Some(SrtStyleCol::Ignored),
        _ => None,
    }
}

/// Parses `Format:` fields under `[V4+ Styles]` / `[V4 Styles]` (`libavcodec/ass_split.c:286-305`).
fn parse_srt_style_format(value: &str, v4_plus: bool) -> Option<Vec<SrtStyleCol>> {
    let mut cols = Vec::new();
    for raw in value.split(',') {
        let name = raw.trim_matches(' ');
        if name.is_empty() || name.contains(' ') {
            return None;
        }
        cols.push(map_style_col(name, v4_plus)?);
    }
    Some(cols)
}

/// Parses `[%15[0-9A-Za-z+ ]]%c` at line start (`libavcodec/ass_split.c:366`).
fn ass_section_name(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('[')?;
    let end = rest.find(']')?;
    let name = rest.get(..end)?;
    if name.is_empty()
        || name.len() > 15
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b' ')
    {
        return None;
    }
    Some(name)
}

fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn has_standalone_cr(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .enumerate()
        .any(|(i, &b)| b == b'\r' && bytes.get(i + 1) != Some(&b'\n'))
}

/// Matches C `convert_int` (`libavcodec/ass_split.c:164-167`): reads optional `i32` or leaves `None` when no digits
/// convert; fails closed (`Err`) on `i32` overflow.
fn parse_c_int_field(val: &str) -> Result<Option<i32>, ()> {
    let mut b = val.as_bytes();
    while matches!(b.first(), Some(&c) if is_c_space(c)) {
        b = b.get(1..).unwrap_or_default();
    }
    let neg = b.first() == Some(&b'-');
    if matches!(b.first(), Some(b'-' | b'+')) {
        b = b.get(1..).unwrap_or_default();
    }
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return Ok(None);
    }
    if digits > 10 {
        return Err(());
    }
    let mut acc = 0i64;
    for &d in b.get(..digits).ok_or(())? {
        acc = acc * 10 + i64::from(d - b'0');
    }
    let signed = if neg { -acc } else { acc };
    i32::try_from(signed).map(Some).map_err(|_| ())
}

/// Matches C `convert_color` (`libavcodec/ass_split.c:172-176`): `&H%8x` (uppercase `&H`) or `%d`.
fn parse_c_color_field(val: &str) -> Result<Option<u32>, ()> {
    let trimmed = val.trim_start_matches(' ');
    if let Some(after) = trimmed.strip_prefix("&H") {
        if matches!(after.as_bytes().first(), Some(&c) if c == b'-' || c == b'+' || is_c_space(c)) {
            return Err(());
        }
        let hex_count = after.bytes().take_while(u8::is_ascii_hexdigit).count();
        if hex_count == 0 {
            return Ok(None);
        }
        if hex_count > 8 {
            return Err(());
        }
        let hex_slice = after.get(..hex_count).ok_or(())?;
        return u32::from_str_radix(hex_slice, 16).map(Some).map_err(|_| ());
    }
    match parse_c_int_field(trimmed)? {
        Some(signed) => Ok(Some(u32::from_ne_bytes(signed.to_ne_bytes()))),
        None => Ok(None),
    }
}

/// Strictly parses `[V4+ Styles]` and `[V4 Styles]` (`ff_ass_split`, `libavcodec/ass_split.c:58-395`) for SubRip
/// encoding (`libavcodec/srtenc.c`). Returns `None` on non-UTF-8, NUL bytes, standalone `\r`, unrecognized `Format:`
/// columns, short `Style:` lines (which bleed across `\n` in C), or overflowing integer fields.
#[must_use]
pub fn parse_srt_styles(data: &[u8]) -> Option<Vec<SrtStyle>> {
    if data.len() as u64 > MAX_PROBE_MEMORY_PER_FILE || data.contains(&0) || has_standalone_cr(data) {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Other,
        V4Plus,
        V4,
    }
    let mut section = Section::Other;
    let mut v4plus_order: Option<Vec<SrtStyleCol>> = None;
    let mut v4_order: Option<Vec<SrtStyleCol>> = None;
    let mut styles = Vec::new();
    let mut lines = text.split('\n').peekable();

    while let Some(raw_line) = lines.next() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.starts_with('[') {
            section = Section::Other;
            let has_following_char = lines.peek().is_some() || raw_line.ends_with('\r');
            if let Some(name) = ass_section_name(line) {
                let after_bracket = line.find(']').and_then(|pos| line.get(pos + 1..)).unwrap_or("");
                if !after_bracket.is_empty() || has_following_char {
                    section = match name {
                        "V4+ Styles" => Section::V4Plus,
                        "V4 Styles" => Section::V4,
                        _ => Section::Other,
                    };
                }
            }
            continue;
        }
        if section == Section::Other || line.starts_with(';') || line.starts_with("!:") {
            continue;
        }
        if let Some((key, _)) = line.split_once(':')
            && key == "Dialogue"
        {
            section = Section::Other;
            continue;
        }
        let v4_plus = section == Section::V4Plus;
        if let Some(value) = line.strip_prefix("Format:") {
            let order = if v4_plus { &mut v4plus_order } else { &mut v4_order };
            if order.is_none() {
                *order = Some(parse_srt_style_format(value, v4_plus)?);
            }
            continue;
        }
        if let Some(value) = line.strip_prefix("Style:") {
            if styles.len() >= MAX_ASS_STYLES {
                return None;
            }
            let order = if v4_plus {
                v4plus_order.as_deref().unwrap_or(&DEFAULT_V4PLUS_STYLE_COLS[..])
            } else {
                v4_order.as_deref().unwrap_or(&DEFAULT_V4_STYLE_COLS[..])
            };
            if order.is_empty() {
                continue;
            }
            // If a `Style:` line has fewer comma fields than `Format:`, `ass_split.c:332` reads into the next line.
            let mut parts = value.splitn(order.len(), ',').collect::<Vec<_>>();
            if parts.len() < order.len() {
                return None;
            }
            let mut st = SrtStyle::default();
            for (col, raw_val) in order.iter().zip(parts.drain(..)) {
                let val = raw_val.trim_start_matches(' ');
                match col {
                    SrtStyleCol::Name => st.name = val.to_owned(),
                    SrtStyleCol::Fontname => st.font_name = Some(val.to_owned()),
                    SrtStyleCol::Fontsize => {
                        if let Some(n) = parse_c_int_field(val).ok()? {
                            st.font_size = n;
                        }
                    }
                    SrtStyleCol::PrimaryColour => {
                        if let Some(c) = parse_c_color_field(val).ok()? {
                            st.primary_color = c;
                        }
                    }
                    SrtStyleCol::Bold => {
                        if let Some(n) = parse_c_int_field(val).ok()? {
                            st.bold = n != 0;
                        }
                    }
                    SrtStyleCol::Italic => {
                        if let Some(n) = parse_c_int_field(val).ok()? {
                            st.italic = n != 0;
                        }
                    }
                    SrtStyleCol::Underline => {
                        if let Some(n) = parse_c_int_field(val).ok()? {
                            st.underline = n != 0;
                        }
                    }
                    SrtStyleCol::Alignment => {
                        if let Some(a) = parse_c_int_field(val).ok()? {
                            st.alignment = if v4_plus {
                                a
                            } else {
                                a + ((a & 4) >> 1) - 5 * i32::from((a & 8) != 0)
                            };
                        }
                    }
                    SrtStyleCol::Ignored => {}
                }
            }
            styles.push(st);
        }
    }
    Some(styles)
}

/// Converts the text of an event to WebVTT cue text. `style` is the event's style name.
pub fn webvtt_text(text: &str, styles: &[AssStyle], style: &str) -> String {
    webvtt_text_indexed(text, &StyleIndex::new(styles), style)
}

fn webvtt_text_indexed(text: &str, styles: &StyleIndex<'_, AssStyle>, style: &str) -> String {
    let b = text.as_bytes();
    let mut w = Writer::new(text.len() + 16);
    w.apply_vtt_style(styles.get(style));
    let (mut i, mut run) = (0usize, None::<usize>);
    // Flushes the plain run [start, i) (its ends are ASCII delimiters or the string ends, so they are char boundaries).
    let flush = |w: &mut Writer, run: &mut Option<usize>, i: usize| {
        if let Some(start) = run.take() {
            w.out.push_str(text.get(start..i).unwrap_or_default());
        }
    };
    'text: while let Some(&c) = b.get(i) {
        if c == b'\\' && matches!(b.get(i + 1), Some(b'n' | b'N')) {
            flush(&mut w, &mut run, i);
            w.out.push('\n');
            i += 2;
        } else if c == b'{' && b.get(i + 1) == Some(&b'\\') {
            flush(&mut w, &mut run, i);
            i += 1;
            while b.get(i) == Some(&b'\\') {
                let (code, next) = (b.get(i + 1).copied(), b.get(i + 2).copied());
                match (code, next) {
                    (Some(c @ (b'b' | b'i' | b's' | b'u')), Some(n @ (b'0' | b'1' | b'\\' | b'}'))) => {
                        i += 2 + usize::from(n == b'0' || n == b'1');
                        // Strikethrough has no WebVTT form: nothing is written.
                        if c != b's' {
                            if n == b'1' {
                                w.open(c);
                            } else {
                                w.close(Some(c));
                            }
                        }
                    }
                    (Some(b'r'), _) => match reset_name_end(b, i) {
                        Some(end) => {
                            w.close(None);
                            w.apply_vtt_style(styles.get(text.get(i + 2..end).unwrap_or_default()));
                            i = end;
                        }
                        None => i = skip_code(b, i),
                    },
                    _ => i = skip_code(b, i),
                }
            }
            if b.get(i) == Some(&b'}') {
                i += 1;
            } else {
                // A block that does not end where the codes end: the reference gives up on the event here.
                break 'text;
            }
        } else {
            run.get_or_insert(i);
            i += 1;
        }
    }
    flush(&mut w, &mut run, i);
    w.close(None);
    w.out
}

/// Converts the dialogue text of an ASS event to SubRip cue markup (`ff_ass_split_override_codes`,
/// `libavcodec/ass_split.c:483-576` + `libavcodec/srtenc.c:44-220`). Returns `None` if a `{\...` override block fails
/// to close (`AVERROR_INVALIDDATA`, which leaves `srtenc`'s tag stack unclosed across frames) or holds an ambiguous
/// numeric/color escape.
#[must_use]
pub fn subrip_text(text: &str, styles: &[SrtStyle], style: &str) -> Option<String> {
    subrip_text_indexed(text, &StyleIndex::new(styles), style)
}

fn subrip_text_indexed(text: &str, styles: &StyleIndex<'_, SrtStyle>, style: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut w = Writer::new(text.len() + 32);
    w.apply_srt_style(styles.get(style));
    let (mut i, mut run) = (0usize, None::<usize>);
    let flush = |w: &mut Writer, run: &mut Option<usize>, i: usize| {
        if let Some(start) = run.take() {
            w.out.push_str(text.get(start..i).unwrap_or_default());
        }
    };
    while let Some(&c) = b.get(i) {
        if c == b'\\' && matches!(b.get(i + 1), Some(b'n' | b'N')) {
            flush(&mut w, &mut run, i);
            w.out.push('\n');
            i += 2;
        } else if c == b'{' && b.get(i + 1) == Some(&b'\\') {
            flush(&mut w, &mut run, i);
            i += 1;
            while b.get(i) == Some(&b'\\') {
                i = apply_srt_override(&mut w, text, b, i, styles)?;
            }
            if b.get(i) == Some(&b'}') {
                i += 1;
            } else {
                // `ff_ass_split_override_codes` returns AVERROR_INVALIDDATA without calling `end`, leaving `srtenc` tags open.
                return None;
            }
        } else {
            run.get_or_insert(i);
            i += 1;
        }
    }
    flush(&mut w, &mut run, i);
    w.close(None);
    Some(w.out)
}

/// Applies one ASS override code starting at `b[i] == b'\\'`, returning the next index at `\` or `}`.
fn apply_srt_override(
    w: &mut Writer,
    text: &str,
    b: &[u8],
    i: usize,
    styles: &StyleIndex<'_, SrtStyle>,
) -> Option<usize> {
    let after1 = b.get(i + 1).copied();
    let after2 = b.get(i + 2).copied();
    // `\b`, `\i`, `\s`, `\u` (`ass_split.c:508-512` + `srt_style_cb`, `srtenc.c:151-156`).
    if let (Some(c @ (b'b' | b'i' | b's' | b'u')), Some(n @ (b'0' | b'1' | b'\\' | b'}'))) = (after1, after2) {
        let next = i + 2 + usize::from(n == b'0' || n == b'1');
        if n == b'1' {
            w.open(c);
        } else {
            w.close(Some(c));
        }
        return Some(next);
    }
    // `\c` and `\[1-4]c` (`ass_split.c:513-518` + `srt_color_cb`, `srtenc.c:158-166`).
    if let Some((color_id, start)) = match (after1, after2) {
        (Some(b'c'), _) => Some((0u8, i + 2)),
        (Some(id @ b'1'..=b'4'), Some(b'c')) => Some((id - b'0', i + 3)),
        _ => None,
    } {
        if let Some((color, next)) = parse_override_color(b, start)? {
            if color_id <= 1 {
                if color == 0xFFFF_FFFF {
                    w.close(Some(b'f'));
                } else {
                    w.push_tag(b'f');
                    w.out
                        .push_str(&format!("<font color=\"#{:06x}\">", ass_bgr_to_rgb(color)));
                }
            }
            return Some(next);
        }
    }
    // `\alpha` and `\[1-4]a` (`ass_split.c:519-524`, `callbacks->alpha == NULL`).
    if let Some(start) = if b.get(i + 1..).is_some_and(|r| r.starts_with(b"alpha")) {
        Some(i + 6)
    } else if matches!(after1, Some(b'1'..=b'4')) && after2 == Some(b'a') {
        Some(i + 3)
    } else {
        None
    } {
        if let Some(next) = parse_override_alpha(b, start)? {
            return Some(next);
        }
    }
    // `\fn` (`ass_split.c:525-528` + `srt_font_name_cb`, `srtenc.c:168-173`).
    if after1 == Some(b'f') && after2 == Some(b'n') {
        if matches!(b.get(i + 3), Some(b'\\' | b'}')) {
            w.close(Some(b'f'));
            return Some(i + 3);
        }
        if let Some(end) = reset_name_end(b, i + 1) {
            let name = text.get(i + 3..end)?;
            w.push_tag(b'f');
            w.out.push_str(&format!("<font face=\"{name}\">"));
            return Some(end);
        }
        return Some(skip_code(b, i));
    }
    // `\fs` (`ass_split.c:529-532` + `srt_font_size_cb`, `srtenc.c:175-180`).
    if after1 == Some(b'f') && after2 == Some(b's') {
        if matches!(b.get(i + 3), Some(b'\\' | b'}')) {
            w.close(Some(b'f'));
            return Some(i + 3);
        }
        if let Some((size, next)) = scan_override_uint(b, i + 3, None)? {
            if let Ok(size_i32) = i32::try_from(size) {
                w.push_tag(b'f');
                w.out.push_str(&format!("<font size=\"{size_i32}\">"));
                return Some(next);
            }
            return None;
        }
        return Some(skip_code(b, i));
    }
    // `\an` and `\a` (`ass_split.c:533-540` + `srt_alignment_cb`, `srtenc.c:182-189`).
    if after1 == Some(b'a') && after2 == Some(b'n') {
        if matches!(b.get(i + 3), Some(b'\\' | b'}')) {
            return Some(i + 3);
        }
        if let Some((an, next)) = scan_override_uint(b, i + 3, Some(1))? {
            if !w.alignment_applied {
                w.out.push_str(&format!("{{\\an{an}}}"));
                w.alignment_applied = true;
            }
            return Some(next);
        }
        return Some(skip_code(b, i));
    }
    if after1 == Some(b'a') {
        if matches!(after2, Some(b'\\' | b'}')) {
            return Some(i + 2);
        }
        if let Some((raw, next)) = scan_override_uint(b, i + 2, Some(2))? {
            let an = (raw & 3)
                + if raw & 4 != 0 {
                    6
                } else if raw & 8 != 0 {
                    3
                } else {
                    0
                };
            if !w.alignment_applied {
                w.out.push_str(&format!("{{\\an{an}}}"));
                w.alignment_applied = true;
            }
            return Some(next);
        }
        return Some(skip_code(b, i));
    }
    // `\r` (`ass_split.c:541-544` + `srt_cancel_overrides_cb`, `srtenc.c:191-195`).
    if after1 == Some(b'r') {
        if let Some(end) = reset_name_end(b, i) {
            w.close(None);
            w.apply_srt_style(styles.get(text.get(i + 2..end)?));
            return Some(end);
        }
        return Some(skip_code(b, i));
    }
    Some(skip_code(b, i))
}

/// Parses `""` or `&H<1..=8 hex>&` followed immediately by `\` or `}`. Returns `Ok(None)` when syntax does not match
/// (caller falls through to `skip_code`), `Err(())` (`None` outer) if `&H` hex has whitespace/sign/`>8` digits.
fn parse_override_color(b: &[u8], start: usize) -> Option<Option<(u32, usize)>> {
    if matches!(b.get(start), Some(b'\\' | b'}')) {
        return Some(Some((0xFFFF_FFFF, start)));
    }
    let rest = b.get(start..)?;
    let Some(after) = rest.strip_prefix(b"&H") else {
        return Some(None);
    };
    if matches!(after.first(), Some(&c) if c == b'-' || c == b'+' || is_c_space(c)) {
        return None;
    }
    let n = after.iter().take_while(|c| c.is_ascii_hexdigit()).count();
    if n == 0 {
        return Some(None);
    }
    if n > 8 || after.get(n) != Some(&b'&') || !matches!(after.get(n + 1), Some(b'\\' | b'}')) {
        if n > 8 && after.get(n) == Some(&b'&') && matches!(after.get(n + 1), Some(b'\\' | b'}')) {
            return None;
        }
        return Some(None);
    }
    let hex_str = std::str::from_utf8(after.get(..n)?).ok()?;
    let color = u32::from_str_radix(hex_str, 16).ok()?;
    Some(Some((color, start + 2 + n + 1)))
}

/// Matches `\alpha` / `\[1-4]a` empty or `&H%2X&` terminated by `\` or `}`.
fn parse_override_alpha(b: &[u8], start: usize) -> Option<Option<usize>> {
    if matches!(b.get(start), Some(b'\\' | b'}')) {
        return Some(Some(start));
    }
    let rest = b.get(start..)?;
    let Some(after) = rest.strip_prefix(b"&H") else {
        return Some(None);
    };
    let n = after.iter().take_while(|c| c.is_ascii_hexdigit()).count();
    if n == 0 {
        return Some(None);
    }
    if n <= 2 && after.get(n) == Some(&b'&') && matches!(after.get(n + 1), Some(b'\\' | b'}')) {
        return Some(Some(start + 2 + n + 1));
    }
    Some(None)
}

/// Scans ASCII digits at `start` (up to `max_digits` if given) ended immediately by `\` or `}`. Returns `None` outer on
/// overflow/ambiguity with C `%u` (whitespace or `-`/`+` after code).
fn scan_override_uint(b: &[u8], start: usize, max_digits: Option<usize>) -> Option<Option<(u32, usize)>> {
    let rest = b.get(start..)?;
    if matches!(rest.first(), Some(&c) if c == b'-' || c == b'+' || is_c_space(c)) {
        return None;
    }
    let limit = max_digits.unwrap_or(rest.len());
    let n = rest.iter().take(limit).take_while(|c| c.is_ascii_digit()).count();
    if n == 0 {
        return Some(None);
    }
    if !matches!(rest.get(n), Some(b'\\' | b'}')) {
        return Some(None);
    }
    if n > 10 {
        return None;
    }
    let val = std::str::from_utf8(rest.get(..n)?).ok()?.parse::<u32>().ok()?;
    Some(Some((val, start + n)))
}

/// Finds the end of a `<= 127`-byte name after a 2-char code (`\r`, `\fn`) ending at `\` or `}`.
fn reset_name_end(b: &[u8], code_at: usize) -> Option<usize> {
    let rest = b.get(code_at + 2..)?;
    let end = rest
        .iter()
        .position(|&x| x == b'\\' || x == b'}')
        .map(|p| code_at + 2 + p)?;
    (end - (code_at + 2) <= MAX_RESET_NAME).then_some(end)
}

/// Skips an override code to the next `\` or `}` (always moves forward).
fn skip_code(b: &[u8], i: usize) -> usize {
    let rest = b.get(i + 1..).unwrap_or_default();
    i + 1 + rest.iter().position(|&x| x == b'\\' || x == b'}').unwrap_or(rest.len())
}

/// The events of a script as cues with WebVTT text (the conversion of [`webvtt_text`]), in script order.
pub fn ass_to_cues(file: &AssFile) -> Vec<Cue> {
    let styles = StyleIndex::new(&file.styles);
    file.events
        .iter()
        .map(|event| Cue {
            start_ms: event.start_ms,
            end_ms: event.end_ms,
            text: webvtt_text_indexed(&event.text, &styles, &event.style),
            identifier: None,
            settings: None,
            style: Some(event.style.clone()),
        })
        .collect()
}

/// The events of a script as cues with SubRip markup (`srtenc.c`), using styles parsed by [`parse_srt_styles`].
#[must_use]
pub fn ass_to_srt_cues(file: &AssFile, styles: &[SrtStyle]) -> Option<Vec<Cue>> {
    let styles = StyleIndex::new(styles);
    file.events
        .iter()
        .map(|event| {
            Some(Cue {
                start_ms: event.start_ms,
                end_ms: event.end_ms,
                text: subrip_text_indexed(&event.text, &styles, &event.style)?,
                identifier: None,
                settings: None,
                style: Some(event.style.clone()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styles() -> Vec<AssStyle> {
        let style = |name: &str, bold, italic, underline| AssStyle {
            name: name.to_owned(),
            bold,
            italic,
            underline,
        };
        vec![
            style("Default", false, false, false),
            style("Bold", true, false, false),
            style("All", true, true, true),
        ]
    }

    fn convert(text: &str, style: &str) -> String {
        webvtt_text(text, &styles(), style)
    }

    #[test]
    fn webvtt_text_line_breaks_and_plain_pass_through() {
        assert_eq!(convert("a\\Nb\\nc", "Default"), "a\nb\nc");
        assert_eq!(convert("c\\hd", "Default"), "c\\hd");
        assert_eq!(convert("{comment}plain & <tag>", "Default"), "{comment}plain & <tag>");
        assert_eq!(convert("héllo → wörld", "Default"), "héllo → wörld");
    }

    #[test]
    fn webvtt_text_style_tags_open_and_close_with_nesting() {
        assert_eq!(
            convert("{\\i1}Italic{\\i0} and {\\b1}bold{\\b0}", "Default"),
            "<i>Italic</i> and <b>bold</b>"
        );
        assert_eq!(
            convert("{\\b1}b{\\i1}bi{\\b0}i{\\i0}n", "Default"),
            "<b>b<i>bi</i></b>in"
        );
        assert_eq!(convert("{\\i1\\b1}both{\\i0\\b0}", "Default"), "<i><b>both</b></i>");
        assert_eq!(convert("{\\i1}never closed", "Default"), "<i>never closed</i>");
        assert_eq!(convert("{\\u1}u{\\u0} {\\s1}s{\\s0}", "Default"), "<u>u</u> s");
        assert_eq!(convert("x{\\b}y", "Default"), "xy");
    }

    #[test]
    fn webvtt_text_style_flags_wrap_the_cue_and_reset_returns_to_a_named_style() {
        assert_eq!(convert("text", "Bold"), "<b>text</b>");
        assert_eq!(convert("text", "All"), "<b><i><u>text</u></i></b>");
        assert_eq!(convert("{\\b1}x", "Bold"), "<b><b>x</b></b>");
        assert_eq!(convert("{\\i1}a{\\r}b", "Bold"), "<b><i>a</i></b>b"); // \r closes all, then applies Default: nothing opened
        assert_eq!(convert("a{\\rAll}b", "Default"), "a<b><i><u>b</u></i></b>");
        assert_eq!(convert("a{\\rNoSuchStyle}b", "Bold"), "<b>a</b>b");
        assert_eq!(convert("text", "Unknown"), "text");
        assert_eq!(convert("text", ""), "text");
    }

    #[test]
    fn webvtt_text_other_override_codes_are_dropped() {
        assert_eq!(
            convert(
                "{\\an8}top {\\c&H0000FF&}red {\\fs40}big{\\r} {\\pos(10,20)}p {\\kf20}k{\\bord2}z",
                "Default"
            ),
            "top red big p kz"
        );
        assert_eq!(convert("{\\fnArial\\i1}f{\\i0}", "Default"), "<i>f</i>");
        assert_eq!(convert("{\\b700}x", "Default"), "x");
        assert_eq!(
            convert("{\\p1}m 0 0 l 10 10{\\p0}after", "Default"),
            "m 0 0 l 10 10after"
        );
    }

    #[test]
    fn webvtt_text_broken_blocks_stop_the_event_without_panicking() {
        assert_eq!(convert("a{\\i1}b{\\i0 oops}c", "Default"), "a<i>b</i>");
        assert_eq!(convert("a{\\i1", "Default"), "a<i></i>");
        assert_eq!(convert("{\\", "Default"), "");
        assert_eq!(convert("{\\r", "Default"), "");
        assert_eq!(convert("\\", "Default"), "\\");
        let many = "{\\i1}".repeat(100);
        assert_eq!(convert(&many, "Default").matches("<i>").count(), 100);
        assert_eq!(convert(&many, "Default").matches("</i>").count(), TAG_STACK_SIZE);
    }

    #[test]
    fn parse_ass_reads_styles_events_and_commas_in_the_text() {
        let script = "[Script Info]\nTitle: x\n\n[V4+ Styles]\nFormat: Name, Fontname, Bold, Italic, Underline\nStyle: Top,Arial,-1,0,0\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 1,0:00:01.50,0:00:02.00,Top,,0,0,0,,Hello, world, again\n";
        let file = parse_ass(script.as_bytes()).expect("valid");
        assert!(file.warnings.is_empty(), "{:?}", file.warnings);
        assert_eq!(
            file.styles,
            [AssStyle {
                name: "Top".into(),
                bold: true,
                italic: false,
                underline: false
            }]
        );
        assert_eq!(file.events.len(), 1);
        let e = &file.events[0];
        assert_eq!(
            (e.layer, e.start_ms, e.end_ms, e.style.as_str(), e.text.as_str()),
            (1, 1500, 2000, "Top", "Hello, world, again")
        );
    }

    #[test]
    fn parse_ass_malformed_cases_a01_a02_a03() {
        let no_events = parse_ass(b"[Script Info]\nTitle: x\n").expect("playable");
        assert!(no_events.events.is_empty());
        assert_eq!(no_events.warnings.len(), 1);
        let short =
            parse_ass(b"[Events]\nDialogue: 0,0:00:01.00\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,ok\n")
                .expect("playable");
        assert_eq!((short.events.len(), short.warnings.len()), (1, 1));
        let mut big = b"[Events]\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,".to_vec();
        big.extend(std::iter::repeat_n(b'x', 1_048_576));
        assert!(parse_ass(&big).is_err());
    }

    #[test]
    fn parse_ass_bad_times_and_limits_drop_the_event() {
        let script = "[Events]\nDialogue: 0,0:00:02.00,0:00:01.00,Default,,0,0,0,,back\nDialogue: 0,99999:00:00.00,99999:00:01.00,Default,,0,0,0,,far\nDialogue: 0,x,0:00:01.00,Default,,0,0,0,,bad\nDialogue: 0,0:00:03.00,0:00:04.00,Default,,0,0,0,,ok\n";
        let file = parse_ass(script.as_bytes()).expect("playable");
        assert_eq!(file.events.len(), 1);
        assert_eq!(file.warnings.len(), 3);
    }

    #[test]
    fn time_reads_centiseconds_like_the_reference() {
        assert_eq!(time(b"0:00:01.50"), Some(1500));
        assert_eq!(time(b"1:02:03.04"), Some(3_723_040));
        assert_eq!(time(b"0:00:00.5"), Some(50));
        assert_eq!(time(b"0:00"), None);
    }

    #[test]
    fn parse_srt_styles_supports_v4_plus_and_v4_ssa_and_fails_closed() {
        let ass_hdr = b"\xEF\xBB\xBF[Script Info]\r\nScriptType: v4.00+\r\n\r\n[V4+ Styles]\r\nFormat: Name, Fontname, Fontsize, PrimaryColour, Bold, Italic, Underline, Alignment\r\nStyle: Default,Arial,16,&H00FFFFFF,0,0,0,2\r\nStyle: Red,Verdana  ,20,&H000000FF,-1,1,1,8\r\nStyle: NegDec,Arial,16,-1,0,0,0,2\r\nStyle: LowerHex,Arial,16,&h000000FF,0,0,0,2\r\n";
        let styles = parse_srt_styles(ass_hdr).expect("valid v4+");
        assert_eq!(styles.len(), 4);
        assert_eq!(styles[1].name, "Red");
        assert_eq!(styles[1].font_name.as_deref(), Some("Verdana  "));
        assert_eq!(
            (styles[1].font_size, styles[1].primary_color, styles[1].alignment),
            (20, 0x00FF, 8)
        );
        assert!(styles[1].bold && styles[1].italic && styles[1].underline);
        assert_eq!(styles[2].primary_color, 0xFFFF_FFFF);
        assert_eq!(styles[3].primary_color, 0);

        let ssa_hdr = b"[V4 Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, TertiaryColour, BackColour, Bold, Italic, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, AlphaLevel, Encoding\nStyle: SsaTop,Tahoma,20,&H0000FF00,0,0,0,-1,0,1,2,2,6,10,10,10,0,1\n";
        let ssa = parse_srt_styles(ssa_hdr).expect("valid v4");
        assert_eq!(ssa[0].alignment, 8);
        assert!(ssa[0].bold && !ssa[0].italic && !ssa[0].underline);

        // Short `Style:` line (would bleed across `\n` in C `ass_split.c:332`) and standalone CR fail closed.
        assert!(parse_srt_styles(b"[V4+ Styles]\nFormat: Name, Fontname, Fontsize\nStyle: Short,Arial\n").is_none());
        assert!(parse_srt_styles(b"[V4+ Styles]\rStyle: A,B\r").is_none());
        assert!(parse_srt_styles(b"[V4+ Styles]\nFormat: Name, UnknownCol\nStyle: A,1\n").is_none());
    }

    #[test]
    fn subrip_text_handles_styles_fonts_colors_alignments_and_resets() {
        let styles = parse_srt_styles(
            b"[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, Bold, Italic, Underline, Alignment\nStyle: Default,Arial,16,&H00FFFFFF,0,0,0,2\nStyle: Alt,Arial,20,&H00FFFFFF,-1,0,0,8\n",
        )
        .unwrap();
        let srt = |text: &str, st: &str| subrip_text(text, &styles, st);

        assert_eq!(
            srt("{\\i1\\s1}both{\\s0}still{\\i0}", "Default").as_deref(),
            Some("<i><s>both</s>still</i>")
        );
        assert_eq!(
            srt("{\\fnVerdana\\fs24}hi{\\fs}mid{\\fn}done", "Default").as_deref(),
            Some("<font face=\"Verdana\"><font size=\"24\">hi</font>mid</font>done")
        );
        assert_eq!(
            srt("{\\1c&H00FF00&}g{\\2c&HFF0000&}x{\\c}done", "Default").as_deref(),
            Some("<font color=\"#00ff00\">gx</font>done")
        );
        assert_eq!(srt("{\\a6}top{\\an5}mid", "Default").as_deref(), Some("{\\an8}topmid"));
        assert_eq!(
            srt("{\\an5}ignored{\\rAlt}again", "Alt").as_deref(),
            Some("<font size=\"20\"><b>{\\an8}ignored</b></font><font size=\"20\"><b>{\\an8}again</b></font>")
        );
        assert_eq!(
            srt("{\\an12}{comment}{}\\alpha&H80&\\N{\\pos(1,2)}x", "Default").as_deref(),
            Some("{comment}{}\\alpha&H80&\nx")
        );
        assert_eq!(
            srt("{\\rDefault\\unknown}{\\alpha&HFF&}ok", "Alt").as_deref(),
            Some("<font size=\"20\"><b>{\\an8}</b></font>ok")
        );
        // Unclosed `{` fails closed instead of leaving `srtenc` stack tags dirty across frames.
        assert!(srt("unclosed{\\i1", "Default").is_none());
        assert!(srt("bad{\\i1 oops}tail", "Default").is_none());
        let many = "{\\i1}".repeat(100);
        let out = srt(&many, "Default").unwrap();
        assert_eq!(out.matches("<i>").count(), 100);
        assert_eq!(out.matches("</i>").count(), TAG_STACK_SIZE);
    }
}
