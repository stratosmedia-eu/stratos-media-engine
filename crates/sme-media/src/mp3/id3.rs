// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2009 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the strict ID3v2 head reader of the MP3 probe, 2026-10-29.
// Derived from: ffmpeg/libavformat/id3v2.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/metadata.c @ 1041abdc962f

//! The ID3v2 tags at the start of an MP3 file as `libavformat/id3v2.c` turns them into the format's metadata
//! (`id3v2_read_internal`, `id3v2_parse`, `read_ttag`, `read_comment`, the key conversions and `merge_date`).
//!
//! The reader serves only what it reproduces exactly: ID3v2.3 and 2.4, no unsynchronisation, no extended header, no
//! frame flags, text (`T…`, `TXXX`) and `COMM` frames in the four text encodings. Everything else FFmpeg acts on (lyrics,
//! pictures, chapters, `PRIV`/`GEOB`, a date to merge, ReplayGain keys, duplicate keys) is an
//! [`Error::Unsupported`](crate::malformed::Error::Unsupported) so that the real ffprobe answers.

use crate::id3v1::genre_name;
use crate::malformed::{Error, Result};
use crate::source::ByteSource;

/// Size of the tag header.
const HEADER_BYTES: usize = 10;
/// Largest tag body read (1 MiB): bigger tags are left to ffprobe, which also reads them in full.
const MAX_TAG_BYTES: usize = 1 << 20;
/// Most tags stacked at the start of a file (FFmpeg loops while a header matches).
const MAX_TAGS: usize = 4;
/// FFmpeg gives up on a frame this large (`tlen > (1<<28)`).
const MAX_FRAME_BYTES: u32 = 1 << 28;
/// The largest genre number FFmpeg names (`ID3v1_GENRE_MAX`).
const GENRE_MAX: u32 = 191;

/// `ff_id3v2_34_metadata_conv`.
const CONV_34: &[(&str, &str)] = &[
    ("TALB", "album"),
    ("TCOM", "composer"),
    ("TCON", "genre"),
    ("TCOP", "copyright"),
    ("TENC", "encoded_by"),
    ("TIT2", "title"),
    ("TLAN", "language"),
    ("TPE1", "artist"),
    ("TPE2", "album_artist"),
    ("TPE3", "performer"),
    ("TPOS", "disc"),
    ("TPUB", "publisher"),
    ("TRCK", "track"),
    ("TSSE", "encoder"),
    ("USLT", "lyrics"),
];
/// `id3v2_2_metadata_conv`.
const CONV_2: &[(&str, &str)] = &[
    ("TAL", "album"),
    ("TCO", "genre"),
    ("TCP", "compilation"),
    ("TT2", "title"),
    ("TEN", "encoded_by"),
    ("TP1", "artist"),
    ("TP2", "album_artist"),
    ("TP3", "performer"),
    ("TRK", "track"),
];
/// `ff_id3v2_4_metadata_conv`.
const CONV_4: &[(&str, &str)] = &[
    ("TCMP", "compilation"),
    ("TDRC", "date"),
    ("TDRL", "date"),
    ("TDEN", "creation_time"),
    ("TSOA", "album-sort"),
    ("TSOP", "artist-sort"),
    ("TSOT", "title-sort"),
    ("TIT1", "grouping"),
];
/// Keys `merge_date` combines into `date`; a file that has one is left to ffprobe.
const DATE_KEYS: &[&str] = &["TYER", "TYE", "TDAT", "TDA", "TIME", "TIM"];

/// What the ID3v2 tags at the start of the file give.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// The metadata in FFmpeg's dictionary order, keys already converted (`title`, `artist`, …).
    pub entries: Vec<(String, String)>,
    /// The offset of the first byte after the tags (footers included).
    pub end: u64,
}

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// FFmpeg's `ff_id3v2_match` on a header.
fn matches(header: &[u8]) -> bool {
    let byte = |i: usize| header.get(i).copied().unwrap_or(0xff);
    header.get(..3) == Some(b"ID3".as_slice())
        && byte(3) != 0xff
        && byte(4) != 0xff
        && (6..10).all(|i| byte(i) & 0x80 == 0)
}

/// The sync-safe tag size of a matching header.
fn tag_size(header: &[u8]) -> usize {
    header
        .get(6..10)
        .map_or(0, |b| b.iter().fold(0usize, |v, &x| (v << 7) | usize::from(x & 0x7f)))
}

/// Reads the ID3v2 tags at the start of `source`.
///
/// # Errors
///
/// [`Error::Unsupported`] for every tag content this reader does not reproduce; [`Error::Io`] for a failing source.
pub fn read(source: &mut dyn ByteSource) -> Result<Head> {
    let len = source.len();
    let mut position = 0u64;
    let mut dict = Dict::default();
    for _ in 0..=MAX_TAGS {
        if len.saturating_sub(position) < HEADER_BYTES as u64 {
            break;
        }
        let mut header = [0u8; HEADER_BYTES];
        source.read_exact_at(position, &mut header)?;
        if !matches(&header) {
            break;
        }
        let size = tag_size(&header);
        if size > MAX_TAG_BYTES {
            return unsupported("an ID3v2 tag above 1 MiB");
        }
        let body_start = position + HEADER_BYTES as u64;
        let available = len.saturating_sub(body_start);
        let readable = usize::try_from(available.min(size as u64)).unwrap_or(0);
        let mut body = vec![0u8; readable];
        source.read_exact_at(body_start, &mut body)?;
        parse_frames(source, body_start, &header, &body, size, &mut dict)?;
        let footer = if header.get(3) == Some(&4) && header.get(5).is_some_and(|f| f & 0x10 != 0) {
            HEADER_BYTES as u64
        } else {
            0
        };
        position = body_start + size as u64 + footer;
        if position > len {
            return unsupported("an ID3v2 tag that ends past the end of the file");
        }
    }
    if position != 0 && len.saturating_sub(position) >= HEADER_BYTES as u64 {
        let mut next = [0u8; HEADER_BYTES];
        source.read_exact_at(position, &mut next)?;
        if matches(&next) {
            return unsupported("more ID3v2 tags than the probe follows");
        }
    }
    Ok(Head {
        entries: dict.finish()?,
        end: position,
    })
}

/// FFmpeg's dictionary as the tags fill it: insertion order, keys compared without case.
#[derive(Debug, Default)]
struct Dict(Vec<(String, String)>);

impl Dict {
    /// `av_dict_set(.., AV_DICT_DONT_OVERWRITE)`.
    fn set_new(&mut self, key: &str, value: String) {
        if !self.0.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
            self.0.push((key.to_owned(), value));
        }
    }

    /// The conversions, `merge_date` and the checks that keep this reader exact.
    fn finish(self) -> Result<Vec<(String, String)>> {
        let mut entries = self.0;
        for table in [CONV_34, CONV_2, CONV_4] {
            for (key, _) in &mut entries {
                if let Some((_, generic)) = table.iter().find(|(native, _)| native.eq_ignore_ascii_case(key)) {
                    *key = (*generic).to_owned();
                }
            }
        }
        for (i, (key, _)) in entries.iter().enumerate() {
            if DATE_KEYS.contains(&key.as_str()) {
                return unsupported("an ID3v2 date frame ffprobe merges (TYER, TDAT, TIME)");
            }
            if key.to_ascii_lowercase().starts_with("replaygain_") {
                return unsupported("a ReplayGain tag in ID3v2");
            }
            if key.is_empty() {
                return unsupported("an ID3v2 text frame without a key");
            }
            if entries
                .iter()
                .skip(i + 1)
                .any(|(other, _)| other.eq_ignore_ascii_case(key))
            {
                return unsupported("two ID3v2 frames with the same key");
            }
        }
        Ok(entries)
    }
}

fn size_to_syncsafe(size: u32) -> u32 {
    (size & 0x7f) + ((size & (0x7f << 8)) >> 1) + ((size & (0x7f << 16)) >> 2) + ((size & (0x7f << 24)) >> 3)
}

/// `check_tag` on the file: 1 for four zero or `A–Z0–9` bytes, 0 for others, -1 when the bytes are not there.
fn check_tag(source: &mut dyn ByteSource, offset: u64) -> Result<i32> {
    let mut tag = [0u8; 4];
    if offset.checked_add(4).is_none_or(|end| end > source.len()) {
        return Ok(-1);
    }
    source.read_exact_at(offset, &mut tag)?;
    let is_tag = tag.iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    Ok(i32::from(tag == [0; 4] || is_tag))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_be_bytes(raw))
}

/// `id3v2_parse` for one tag: its frames into `dict`.
fn parse_frames(
    source: &mut dyn ByteSource,
    body_start: u64,
    header: &[u8],
    body: &[u8],
    declared: usize,
    dict: &mut Dict,
) -> Result<()> {
    let version = header.get(3).copied().unwrap_or(0);
    let flags = header.get(5).copied().unwrap_or(0);
    if !matches!(version, 3 | 4) {
        return unsupported("an ID3v2 tag that is not version 2.3 or 2.4");
    }
    if flags & 0x80 != 0 {
        return unsupported("an unsynchronised ID3v2 tag");
    }
    if flags & 0x40 != 0 {
        return unsupported("an ID3v2 extended header");
    }
    let mut remaining = i64::try_from(declared).unwrap_or(i64::MAX);
    let mut pos = 0usize;
    while remaining >= HEADER_BYTES as i64 {
        let Some(id) = body.get(pos..pos + 4) else {
            break;
        };
        let id = id.to_vec();
        let Some(raw_size) = be32(body, pos + 4) else {
            break;
        };
        let mut frame_len = raw_size;
        if version == 4 && frame_len > 0x7f {
            let cursor = body_start + pos as u64 + 8;
            if i64::from(frame_len) < remaining {
                let synced = size_to_syncsafe(frame_len);
                if check_tag(source, cursor + 2 + u64::from(synced))? == 1 {
                    frame_len = synced;
                } else if check_tag(source, cursor + 2 + u64::from(frame_len))? != 1 {
                    break;
                }
            } else {
                frame_len = size_to_syncsafe(frame_len);
            }
        }
        let Some(frame_flags) = body
            .get(pos + 8..pos + 10)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_be_bytes)
        else {
            break;
        };
        if frame_len > MAX_FRAME_BYTES {
            break;
        }
        remaining -= HEADER_BYTES as i64 + i64::from(frame_len);
        if remaining < 0 {
            break;
        }
        let payload_start = pos + HEADER_BYTES;
        let next = usize::try_from(frame_len)
            .ok()
            .and_then(|n| payload_start.checked_add(n))
            .unwrap_or(usize::MAX);
        if frame_len == 0 {
            pos = payload_start;
            continue;
        }
        if frame_flags != 0 {
            return unsupported("an ID3v2 frame with flags");
        }
        let first = id.first().copied().unwrap_or(0);
        let payload = body.get(payload_start..next).unwrap_or_default();
        if first == 0 {
            break;
        }
        let name = std::str::from_utf8(&id).unwrap_or("");
        if name.len() != 4 || !name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
            return unsupported("an ID3v2 frame id outside A–Z and 0–9");
        }
        match name {
            "USLT" | "APIC" | "GEOB" | "CHAP" | "PRIV" => {
                return unsupported("an ID3v2 lyrics, picture, chapter or private frame");
            }
            "COMM" => read_comment(payload, dict)?,
            _ if first == b'T' => read_text(name, payload, dict)?,
            _ => {}
        }
        pos = next;
    }
    Ok(())
}

/// `decode_str`: the string (UTF-8) and the bytes used; `None` where FFmpeg logs an error and drops the frame.
fn decode_str(encoding: u8, data: &[u8]) -> Result<Option<(String, usize)>> {
    if data.is_empty() {
        return Ok(Some((String::new(), 0)));
    }
    match encoding {
        0 | 3 => {
            let end = data.iter().position(|&b| b == 0);
            let text = data.get(..end.unwrap_or(data.len())).unwrap_or_default();
            let used = end.map_or(data.len(), |n| n + 1);
            let value = if encoding == 0 {
                text.iter().copied().map(char::from).collect()
            } else {
                match std::str::from_utf8(text) {
                    Ok(text) => text.to_owned(),
                    Err(_) => return unsupported("ID3v2 text that is not valid UTF-8"),
                }
            };
            Ok(Some((value, used)))
        }
        1 | 2 => {
            let (mut pos, little) = if encoding == 1 {
                let Some(bom) = data.get(..2) else {
                    return Ok(None);
                };
                match bom {
                    [0xff, 0xfe] => (2, true),
                    [0xfe, 0xff] => (2, false),
                    [0, 0] => return Ok(Some((String::new(), 2))),
                    _ => return Ok(None),
                }
            } else {
                (0, false)
            };
            let mut units = Vec::new();
            while let Some(pair) = data.get(pos..pos + 2) {
                let unit = match (pair.first(), pair.get(1)) {
                    (Some(&a), Some(&b)) if little => u16::from_le_bytes([a, b]),
                    (Some(&a), Some(&b)) => u16::from_be_bytes([a, b]),
                    _ => break,
                };
                pos += 2;
                if unit == 0 {
                    break;
                }
                units.push(unit);
            }
            match String::from_utf16(&units) {
                Ok(text) => Ok(Some((text, pos))),
                Err(_) => unsupported("ID3v2 UTF-16 text with an unpaired surrogate"),
            }
        }
        _ => unsupported("an ID3v2 text encoding other than 0 to 3"),
    }
}

/// The integer `sscanf("%d")` reads at the start of `text` (leading white space, a sign, digits), as the unsigned
/// value FFmpeg compares; `None` when there is none or the digits could overflow.
fn scan_int(text: &str) -> Result<Option<u32>> {
    let trimmed = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let count = digits.bytes().take_while(u8::is_ascii_digit).count();
    if count == 0 {
        return Ok(None);
    }
    if count > 9 {
        return unsupported("an ID3v2 genre number with more than nine digits");
    }
    let value: u32 = digits.get(..count).and_then(|d| d.parse().ok()).unwrap_or(0);
    Ok(Some(if negative { value.wrapping_neg() } else { value }))
}

/// `read_ttag`.
fn read_text(key: &str, payload: &[u8], dict: &mut Dict) -> Result<()> {
    let Some((&encoding, rest)) = payload.split_first() else {
        return Ok(());
    };
    let Some((first, used)) = decode_str(encoding, rest)? else {
        return Ok(());
    };
    if key == "TCON" {
        let genre = match first.strip_prefix('(') {
            Some(inner) => scan_int(inner)?,
            None => None,
        };
        let genre = match genre {
            Some(g) => Some(g),
            None => scan_int(&first)?,
        };
        if let Some(name) = genre
            .filter(|&g| g <= GENRE_MAX)
            .and_then(|g| u8::try_from(g).ok())
            .and_then(genre_name)
        {
            dict.set_new(key, name.to_owned());
            return Ok(());
        }
    }
    if key == "TXXX" {
        let Some((value, _)) = decode_str(encoding, rest.get(used..).unwrap_or_default())? else {
            return Ok(());
        };
        dict.set_new(&first, value);
    } else if !first.is_empty() {
        dict.set_new(key, first);
    }
    Ok(())
}

/// `read_comment`.
fn read_comment(payload: &[u8], dict: &mut Dict) -> Result<()> {
    let Some(&encoding) = payload.first() else {
        return Ok(());
    };
    let Some(rest) = payload.get(4..) else {
        return Ok(());
    };
    let Some((descriptor, used)) = decode_str(encoding, rest)? else {
        return Ok(());
    };
    let Some((value, _)) = decode_str(encoding, rest.get(used..).unwrap_or_default())? else {
        return Ok(());
    };
    let key = if descriptor.is_empty() { "comment" } else { &descriptor };
    dict.set_new(key, value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    fn tag(version: u8, frames: &[u8]) -> Vec<u8> {
        let mut out = b"ID3".to_vec();
        out.extend([version, 0, 0]);
        let size = frames.len();
        out.extend([
            ((size >> 21) & 0x7f) as u8,
            ((size >> 14) & 0x7f) as u8,
            ((size >> 7) & 0x7f) as u8,
            (size & 0x7f) as u8,
        ]);
        out.extend(frames);
        out
    }

    fn frame(version: u8, id: &str, payload: &[u8]) -> Vec<u8> {
        let mut out = id.as_bytes().to_vec();
        let n = payload.len();
        if version == 4 {
            out.extend([0, 0, ((n >> 7) & 0x7f) as u8, (n & 0x7f) as u8]);
        } else {
            out.extend((n as u32).to_be_bytes());
        }
        out.extend([0, 0]);
        out.extend(payload);
        out
    }

    fn head(bytes: &[u8]) -> Result<Head> {
        read(&mut SliceSource::new(bytes))
    }

    #[test]
    fn text_frames_are_converted_in_file_order() {
        for version in [3u8, 4] {
            let mut frames = frame(version, "TIT2", b"\x03Song");
            frames.extend(frame(version, "TCON", b"\x00(17)"));
            frames.extend(frame(version, "TXXX", b"\x03key\0value"));
            frames.extend(frame(version, "COMM", b"\x00eng\0Note"));
            let got = head(&tag(version, &frames)).unwrap();
            assert_eq!(
                got.entries,
                vec![
                    ("title".to_owned(), "Song".to_owned()),
                    ("genre".to_owned(), "Rock".to_owned()),
                    ("key".to_owned(), "value".to_owned()),
                    ("comment".to_owned(), "Note".to_owned()),
                ]
            );
            assert_eq!(got.end, 10 + frames.len() as u64);
        }
    }

    #[test]
    fn utf16_and_latin1_text_become_utf8() {
        let mut frames = frame(3, "TPE1", b"\x01\xff\xfeA\0\xe9\0\0\0");
        frames.extend(frame(3, "TALB", b"\x00caf\xe9\0"));
        let got = head(&tag(3, &frames)).unwrap();
        assert_eq!(got.entries.first().map(|e| e.1.as_str()), Some("Aé"));
        assert_eq!(got.entries.get(1).map(|e| e.1.as_str()), Some("café"));
    }

    #[test]
    fn first_value_wins_and_empty_text_is_dropped() {
        let mut frames = frame(3, "TIT2", b"\x03One");
        frames.extend(frame(3, "TIT2", b"\x03Two"));
        frames.extend(frame(3, "TALB", b"\x03"));
        let got = head(&tag(3, &frames)).unwrap();
        assert_eq!(got.entries, vec![("title".to_owned(), "One".to_owned())]);
    }

    #[test]
    fn what_the_reader_does_not_reproduce_is_unsupported() {
        for id in ["APIC", "PRIV", "GEOB", "CHAP", "USLT", "TYER"] {
            let frames = frame(3, id, b"\x03abcd");
            assert!(matches!(head(&tag(3, &frames)), Err(Error::Unsupported(_))), "{id}");
        }
        let mut flagged = frame(3, "TIT2", b"\x03Song");
        flagged[9] = 1;
        assert!(matches!(head(&tag(3, &flagged)), Err(Error::Unsupported(_))));
        assert!(matches!(head(&tag(2, &[0; 20])), Err(Error::Unsupported(_))));
    }

    #[test]
    fn genre_text_follows_sscanf() {
        assert_eq!(scan_int("(17)Rock").ok(), Some(None));
        assert_eq!(scan_int(" 17x").ok(), Some(Some(17)));
        assert_eq!(scan_int("-3").ok(), Some(Some(3u32.wrapping_neg())));
        assert_eq!(scan_int("Rock").ok(), Some(None));
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = b"ID3\x04\0\0\0\0\x01\x20".to_vec();
            data.extend(bytes);
            let _ = head(&data);
        }
    }
}
