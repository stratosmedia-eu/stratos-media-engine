// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: ported to Rust (key table, Macintosh character table, rules of the text
// boxes and of `creation_time`) with bounds-checked slices, 2026-10-23.
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f

//! The tags ffprobe prints for an MP4/MOV file: the `ftyp` brands, `creation_time`, the handler name, the
//! compressor name, and the text boxes of `udta` and `meta`/`ilst` with the keys FFmpeg's demuxer gives them.
//!
//! A [`TagList`] is complete only when every box that could give a tag was understood; a box this reader does not handle
//! (a genre number, a location, a language code of the old Macintosh table) clears [`TagList::complete`], so the `sme`
//! program leaves such a file to the real ffprobe instead of printing too few tags. Nothing here panics on file content.

use crate::probe::Payload;
use crate::tag_list::{MAX_TAG_VALUE, TagList, c_string, timestamp_string};

/// How the box content becomes a value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A string (UTF-8, or Macintosh Roman for the old text boxes).
    Text,
    /// The first byte of the value as a number.
    Int8,
    /// The fourth byte of the value as a number (three padding bytes first).
    Int8Skip3,
    /// A track or disc number: `n` or `n/total`.
    TrackOrDisc,
    /// A box FFmpeg reads with code this reader does not have (genre number, location, moments, raw dumps).
    Unsupported,
}

/// The text boxes and their tag keys (`mov_read_udta_string`).
const KEYS: &[(&[u8; 4], &str, Kind)] = &[
    (b"@PRM", "premiere_version", Kind::Unsupported),
    (b"@PRQ", "quicktime_version", Kind::Unsupported),
    (b"aART", "album_artist", Kind::Text),
    (b"akID", "account_type", Kind::Int8),
    (b"apID", "account_id", Kind::Text),
    (b"catg", "category", Kind::Text),
    (b"cpil", "compilation", Kind::Int8),
    (b"cprt", "copyright", Kind::Text),
    (b"desc", "description", Kind::Text),
    (b"disk", "disc", Kind::TrackOrDisc),
    (b"egid", "episode_uid", Kind::Int8),
    (b"FIRM", "firmware", Kind::Unsupported),
    (b"gnre", "genre", Kind::Unsupported),
    (b"hdvd", "hd_video", Kind::Int8),
    (b"keyw", "keywords", Kind::Text),
    (b"ldes", "synopsis", Kind::Text),
    (b"manu", "make", Kind::Text),
    (b"modl", "model", Kind::Text),
    (b"name", "name", Kind::Text),
    (b"pcst", "podcast", Kind::Int8),
    (b"pgap", "gapless_playback", Kind::Int8),
    (b"purd", "purchase_date", Kind::Text),
    (b"rtng", "rating", Kind::Int8),
    (b"soaa", "sort_album_artist", Kind::Text),
    (b"soal", "sort_album", Kind::Text),
    (b"soar", "sort_artist", Kind::Text),
    (b"soco", "sort_composer", Kind::Text),
    (b"sonm", "sort_name", Kind::Text),
    (b"sosn", "sort_show", Kind::Text),
    (b"stik", "media_type", Kind::Int8),
    (b"trkn", "track", Kind::TrackOrDisc),
    (b"tven", "episode_id", Kind::Text),
    (b"tves", "episode_sort", Kind::Int8Skip3),
    (b"tvnn", "network", Kind::Text),
    (b"tvsh", "show", Kind::Text),
    (b"tvsn", "season_number", Kind::Int8Skip3),
    (b"\xa9ART", "artist", Kind::Text),
    (b"\xa9PRD", "producer", Kind::Text),
    (b"\xa9alb", "album", Kind::Text),
    (b"\xa9aut", "artist", Kind::Text),
    (b"\xa9chp", "chapter", Kind::Text),
    (b"\xa9cmt", "comment", Kind::Text),
    (b"\xa9com", "composer", Kind::Text),
    (b"\xa9cpy", "copyright", Kind::Text),
    (b"\xa9day", "date", Kind::Text),
    (b"\xa9dir", "director", Kind::Text),
    (b"\xa9dis", "disclaimer", Kind::Text),
    (b"\xa9ed1", "edit_date", Kind::Text),
    (b"\xa9enc", "encoder", Kind::Text),
    (b"\xa9fmt", "original_format", Kind::Text),
    (b"\xa9gen", "genre", Kind::Text),
    (b"\xa9grp", "grouping", Kind::Text),
    (b"\xa9hst", "host_computer", Kind::Text),
    (b"\xa9inf", "comment", Kind::Text),
    (b"\xa9lyr", "lyrics", Kind::Text),
    (b"\xa9mak", "make", Kind::Text),
    (b"\xa9mod", "model", Kind::Text),
    (b"\xa9nam", "title", Kind::Text),
    (b"\xa9ope", "original_artist", Kind::Text),
    (b"\xa9prd", "producer", Kind::Text),
    (b"\xa9prf", "performers", Kind::Text),
    (b"\xa9req", "playback_requirements", Kind::Text),
    (b"\xa9src", "original_source", Kind::Text),
    (b"\xa9st3", "subtitle", Kind::Text),
    (b"\xa9swr", "encoder", Kind::Text),
    (b"\xa9too", "encoder", Kind::Text),
    (b"\xa9trk", "track", Kind::Text),
    (b"\xa9url", "URL", Kind::Text),
    (b"\xa9wrn", "warning", Kind::Text),
    (b"\xa9wrt", "composer", Kind::Text),
    (b"\xa9xyz", "location", Kind::Text),
    (b"HMMT", "", Kind::Unsupported),
    (b"loci", "", Kind::Unsupported),
];

/// The Macintosh Roman characters 0x80 to 0xFF (`mac_to_unicode`).
const MAC_TO_UNICODE: [u16; 128] = [
    0x00C4, 0x00C5, 0x00C7, 0x00C9, 0x00D1, 0x00D6, 0x00DC, 0x00E1, 0x00E0, 0x00E2, 0x00E4, 0x00E3, 0x00E5, 0x00E7,
    0x00E9, 0x00E8, 0x00EA, 0x00EB, 0x00ED, 0x00EC, 0x00EE, 0x00EF, 0x00F1, 0x00F3, 0x00F2, 0x00F4, 0x00F6, 0x00F5,
    0x00FA, 0x00F9, 0x00FB, 0x00FC, 0x2020, 0x00B0, 0x00A2, 0x00A3, 0x00A7, 0x2022, 0x00B6, 0x00DF, 0x00AE, 0x00A9,
    0x2122, 0x00B4, 0x00A8, 0x2260, 0x00C6, 0x00D8, 0x221E, 0x00B1, 0x2264, 0x2265, 0x00A5, 0x00B5, 0x2202, 0x2211,
    0x220F, 0x03C0, 0x222B, 0x00AA, 0x00BA, 0x03A9, 0x00E6, 0x00F8, 0x00BF, 0x00A1, 0x00AC, 0x221A, 0x0192, 0x2248,
    0x2206, 0x00AB, 0x00BB, 0x2026, 0x00A0, 0x00C0, 0x00C3, 0x00D5, 0x0152, 0x0153, 0x2013, 0x2014, 0x201C, 0x201D,
    0x2018, 0x2019, 0x00F7, 0x25CA, 0x00FF, 0x0178, 0x2044, 0x20AC, 0x2039, 0x203A, 0xFB01, 0xFB02, 0x2021, 0x00B7,
    0x201A, 0x201E, 0x2030, 0x00C2, 0x00CA, 0x00C1, 0x00CB, 0x00C8, 0x00CD, 0x00CE, 0x00CF, 0x00CC, 0x00D3, 0x00D4,
    0xF8FF, 0x00D2, 0x00DA, 0x00DB, 0x00D9, 0x0131, 0x02C6, 0x02DC, 0x00AF, 0x02D8, 0x02D9, 0x02DA, 0x00B8, 0x02DD,
    0x02DB, 0x02C7,
];

/// Macintosh Roman to UTF-8 (`mov_read_mac_string`).
pub fn mac_string(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|&b| {
            if b < 0x80 {
                char::from(b)
            } else {
                MAC_TO_UNICODE
                    .get(usize::from(b) - 0x80)
                    .and_then(|&c| char::from_u32(u32::from(c)))
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
            }
        })
        .collect()
}

/// `major_brand`, `minor_version` and `compatible_brands` of the `ftyp` payload (`mov_read_ftyp`).
pub fn ftyp_tags(payload: &[u8], tags: &mut TagList) {
    let mut p = Payload::new(payload);
    let (Some(brand), Some(minor)) = (p.bytes(4), p.u32()) else {
        tags.complete = false;
        return;
    };
    let rest = p.bytes(p.remaining()).unwrap_or_default();
    match (c_string(brand), c_string(rest)) {
        (Some(brand), Some(compatible)) => {
            tags.set("major_brand", brand);
            tags.set("minor_version", minor.to_string());
            tags.set("compatible_brands", compatible);
        }
        _ => tags.complete = false,
    }
}

/// The `creation_time` tag of a `mvhd` or `mdhd` payload (`mov_metadata_creation_time`): seconds since 1904 as an ISO
/// 8601 time with microseconds. Nothing for a zero time.
pub fn creation_time(payload: &[u8], tags: &mut TagList) {
    let mut p = Payload::new(payload);
    let Some(version_flags) = p.u32() else {
        tags.complete = false;
        return;
    };
    let time = if version_flags >> 24 == 1 {
        match p.u64().map(i64::try_from) {
            Some(Ok(time)) => time,
            // Negative: FFmpeg prints no tag.
            Some(Err(_)) => return,
            None => {
                tags.complete = false;
                return;
            }
        }
    } else {
        let Some(mut time) = p.u32().map(i64::from) else {
            tags.complete = false;
            return;
        };
        if time > 0 && time < MAC_TO_UNIX_SECONDS {
            // "Detected creation time before 1970, parsing as unix timestamp."
            time += MAC_TO_UNIX_SECONDS;
        }
        time
    };
    if time == 0 {
        return;
    }
    let unix = time - MAC_TO_UNIX_SECONDS;
    match unix.checked_mul(1_000_000).and_then(timestamp_string) {
        Some(text) => tags.set("creation_time", text),
        None => tags.complete = false,
    }
}

/// Seconds between 1904-01-01 and 1970-01-01.
const MAC_TO_UNIX_SECONDS: i64 = 2_082_844_800;

/// The `handler_name` of an `hdlr` payload (`mov_read_hdlr`): the C string after the 24 bytes of fields; in a QuickTime
/// file (no `ftyp`, or the `qt  ` brand) a Pascal string, whose length byte is dropped.
pub fn handler_name(payload: &[u8], isom: bool, tags: &mut TagList) {
    let Some(name) = payload.get(24..).filter(|n| !n.is_empty()) else {
        return;
    };
    let pascal = !isom && usize::from(name.first().copied().unwrap_or(0)) == name.len() - 1;
    let text = if pascal { name.get(1..) } else { Some(name) };
    match text.and_then(c_string) {
        Some(text) if !text.is_empty() => tags.set_if_absent("handler_name", text),
        Some(_) => {}
        None => tags.complete = false,
    }
}

/// The `encoder` tag from the compressor name of a video sample entry: a Pascal string of 31 bytes in Macintosh Roman
/// (`mov_parse_stsd_video`), shortened by FFmpeg's 31-byte buffer.
pub fn compressor_name(field: &[u8; 32], tags: &mut TagList) {
    let len = usize::from(field[0]).min(31);
    let text = mac_string(field.get(1..=len).unwrap_or_default());
    let end = text.find('\0').unwrap_or(text.len());
    let text = text.get(..end).unwrap_or_default();
    if text.len() > 31 {
        // FFmpeg cuts the UTF-8 at 31 bytes, maybe inside a character.
        tags.complete = false;
    } else if !text.is_empty() {
        tags.set("encoder", text.to_owned());
    }
}

/// The boxes laid one after the other in `data`, as `(type, payload)`; stops at the first box that is not complete (a size
/// below 8 or past the end). A size of 0 runs to the end; the 64-bit size form is not followed.
pub(crate) fn sub_boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let fourcc: [u8; 4] = rest.get(4..8)?.try_into().ok()?;
        let size = if size == 0 { rest.len() } else { size };
        if size < 8 || size == 1 {
            return None;
        }
        let payload = rest.get(8..size)?;
        rest = rest.get(size..)?;
        Some((fourcc, payload))
    })
}

/// The items of a `meta` box (`mov_read_meta`, `mov_read_ilst`): FFmpeg looks for the `hdlr` box in steps of four bytes
/// (an ISO `meta` has version and flags in front, a QuickTime one has not) and reads the boxes from there; the items are
/// the children of `ilst`. A `keys` box (QuickTime metadata keys, named by index) is not followed: the list is marked
/// incomplete.
pub fn meta_items(payload: &[u8], target: &mut TagList, mut file: Option<&mut TagList>) {
    let Some(start) = (4..payload.len().saturating_sub(3))
        .step_by(4)
        .find(|&i| payload.get(i..i + 4) == Some(b"hdlr"))
        .and_then(|i| i.checked_sub(4))
    else {
        return;
    };
    for (fourcc, body) in sub_boxes(payload.get(start..).unwrap_or_default()) {
        match &fourcc {
            b"keys" => target.complete = false,
            b"ilst" => {
                for (item, data) in sub_boxes(body) {
                    text_box(item, data, Source::Ilst, target, file.as_deref_mut());
                }
            }
            _ => {}
        }
    }
}

/// Whether a `meta` payload's `ilst` has an item `fourcc` (`covr`: a cover picture, which ffprobe lists as a stream).
pub fn meta_has_item(payload: &[u8], fourcc: [u8; 4]) -> bool {
    let Some(start) = (4..payload.len().saturating_sub(3))
        .step_by(4)
        .find(|&i| payload.get(i..i + 4) == Some(b"hdlr"))
        .and_then(|i| i.checked_sub(4))
    else {
        return false;
    };
    sub_boxes(payload.get(start..).unwrap_or_default())
        .filter(|(name, _)| name == b"ilst")
        .any(|(_, body)| sub_boxes(body).any(|(item, _)| item == fourcc))
}

/// Where a text box was found, which decides the layout of its content.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A direct child of `udta`: a 16-bit length and a language code, then the text.
    Udta,
    /// A child of `ilst`: a `data` box with a type.
    Ilst,
}

/// Reads one text box (`mov_read_udta_string`) into `target` (the stream's or the file's tags). The number boxes always
/// go to the file's tags, as FFmpeg's helpers write to the file's metadata whatever the box's place: `file` is those
/// tags when `target` is a stream's, `None` when `target` is the file's.
pub fn text_box(fourcc: [u8; 4], payload: &[u8], source: Source, target: &mut TagList, file: Option<&mut TagList>) {
    let Some(&(_, key, kind)) = KEYS.iter().find(|(f, _, _)| **f == fourcc) else {
        return;
    };
    if kind == Kind::Unsupported {
        target.complete = false;
        return;
    }
    if payload.len() > MAX_TAG_VALUE {
        target.complete = false;
        return;
    }
    // The part of the payload the value is read from, its data type, and the language code (udta only).
    let (value, data_type, langcode, raw) = match source {
        Source::Ilst if payload.len() > 8 => {
            let mut p = Payload::new(payload);
            let (Some(size), Some(tag), Some(data_type), Some(_)) = (p.u32(), p.bytes(4), p.u32(), p.u32()) else {
                return;
            };
            if tag != b"data" || size as usize > payload.len() || size < 16 {
                return;
            }
            let all = payload.get(16..).unwrap_or_default();
            (all, data_type, 0u16, false)
        }
        Source::Udta if payload.len() > 4 => {
            let mut p = Payload::new(payload);
            let (Some(len), Some(lang)) = (p.u16(), p.u16()) else {
                return;
            };
            if usize::from(len) > payload.len() {
                // "UDTA parsing failed retrying raw": the whole box is the text.
                (payload, 0, 0, true)
            } else {
                (payload.get(4..).unwrap_or_default(), 0, lang, false)
            }
        }
        _ => (payload, 0, 0, true),
    };
    // The length of the string: the data box's size, the 16-bit length, or the box.
    let str_len = match source {
        Source::Ilst if !raw => payload
            .get(..4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, |b| u32::from_be_bytes(b) as usize)
            .saturating_sub(16),
        Source::Udta if !raw => payload
            .get(..2)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map_or(0, |b| usize::from(u16::from_be_bytes(b))),
        _ => payload.len(),
    };
    let language = if raw || source == Source::Ilst {
        None
    } else {
        match langcode {
            0 => Some("eng".to_owned()),
            0x7FFF => None,
            code if code >= 0x400 => Some(
                [(code >> 10) & 0x1F, (code >> 5) & 0x1F, code & 0x1F]
                    .iter()
                    .map(|&v| char::from(0x60 + v as u8))
                    .collect(),
            ),
            // An old Macintosh language code: FFmpeg's table is not ported.
            _ => {
                target.complete = false;
                return;
            }
        }
    };
    let text = match kind {
        Kind::Int8 | Kind::Int8Skip3 | Kind::TrackOrDisc => {
            let number = number_value(kind, value, str_len);
            let file = file.unwrap_or(target);
            if let Some(number) = number {
                file.set(key, number);
            } else {
                file.complete = false;
            }
            return;
        }
        _ => string_value(value, str_len, data_type, langcode, raw),
    };
    let Some(text) = text else {
        // A type FFmpeg skips (UTF-16, pictures) prints no tag either; a value that does not fit is unknown.
        if string_is_skipped(data_type) {
            return;
        }
        target.complete = false;
        return;
    };
    target.set(key, text.clone());
    if let Some(language) = language.filter(|l| l != "und") {
        target.set(&format!("{key}-{language}"), text);
    }
}

/// `true` for the data types FFmpeg does not turn into a string (it logs "Skipping unhandled metadata").
fn string_is_skipped(data_type: u32) -> bool {
    data_type > 1 && data_type != 4 && !matches!(data_type, 3 | 21..=23)
}

fn number_value(kind: Kind, value: &[u8], len: usize) -> Option<String> {
    let mut p = Payload::new(value);
    match kind {
        Kind::Int8 => p.u8().map(|v| v.to_string()),
        Kind::Int8Skip3 => {
            p.skip(3)?;
            p.u8().map(|v| v.to_string())
        }
        _ => {
            p.skip(2)?;
            let current = p.u16()? as i16;
            let total = if len >= 6 { p.u16()? as i16 } else { 0 };
            Some(if total == 0 {
                current.to_string()
            } else {
                format!("{current}/{total}")
            })
        }
    }
}

fn string_value(value: &[u8], len: usize, data_type: u32, langcode: u16, raw: bool) -> Option<String> {
    let bytes = value.get(..len)?;
    if !raw && (data_type == 3 || (data_type == 0 && (langcode < 0x400 || langcode == 0x7FFF))) {
        let text = mac_string(bytes);
        let end = text.find('\0').unwrap_or(text.len());
        return text.get(..end).map(str::to_owned);
    }
    match data_type {
        21 => Some(match len {
            1 => i32::from(i8::from_be_bytes([*bytes.first()?])).to_string(),
            2 => i16::from_be_bytes(bytes.try_into().ok()?).to_string(),
            3 => (i32::from_be_bytes([0, *bytes.first()?, *bytes.get(1)?, *bytes.get(2)?]) << 8 >> 8).to_string(),
            4 => i32::from_be_bytes(bytes.try_into().ok()?).to_string(),
            _ => "0".to_owned(),
        }),
        22 => Some(match len {
            1 => u32::from(*bytes.first()?).to_string(),
            2 => u16::from_be_bytes(bytes.try_into().ok()?).to_string(),
            3 => u32::from_be_bytes([0, *bytes.first()?, *bytes.get(1)?, *bytes.get(2)?]).to_string(),
            4 => u32::from_be_bytes(bytes.try_into().ok()?).to_string(),
            _ => "0".to_owned(),
        }),
        23 if len >= 4 => {
            let v = f32::from_be_bytes(bytes.get(..4)?.try_into().ok()?);
            v.is_finite().then(|| format!("{:.6}", f64::from(v)))
        }
        0 | 1 | 4 => c_string(bytes),
        _ => None,
    }
}
