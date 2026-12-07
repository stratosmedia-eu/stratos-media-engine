// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Benjamin Zores <ben@geexbox.org>
// Copyright (c) Stratos Contributors. Modified: parse bounded APEv2 tags, 2026-10-29.
// Derived from: ffmpeg/libavformat/apetag.c @ 1041abdc962f
//
//! Parses APEv2 footer fields, text items, and borrowed binary item ranges.

use std::ops::Range;

use crate::malformed::Malformed;
use crate::source::ByteSource;
use crate::tag_list::TagList;

const PREAMBLE: &[u8; 8] = b"APETAGEX";
const FOOTER_BYTES: usize = 32;
const MAX_TAG_BYTES: usize = 16 * 1024 * 1024 + FOOTER_BYTES;
const MAX_FIELDS: usize = 65_536;
const MAX_FIELD_BYTES: usize = 16 * 1024 * 1024;
// FFmpeg's key buffer is 1024 bytes; its loop reads at most 1023 and needs the terminator among them.
const MAX_KEY_BYTES: usize = 1022;
const FLAG_CONTAINS_HEADER: u32 = 1 << 31;
const FLAG_IS_HEADER: u32 = 1 << 29;
const FLAG_IS_BINARY: u32 = 1 << 1;

/// Value carried by an APE item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApeValue {
    /// Text item bytes up to the first NUL, as FFmpeg stores them (a C string).
    Text(Vec<u8>),
    /// Binary item filename and its byte range in the original input.
    Binary {
        /// Filename stored at the start of the APE binary item.
        filename: String,
        /// Range of binary payload bytes in the source file.
        data: Range<usize>,
    },
}

/// One APE key/value item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApeItem {
    /// Printable ASCII item key.
    pub key: String,
    /// Text bytes or a borrowed binary range.
    pub value: ApeValue,
}

/// Parsed APE footer and its field list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApeTag {
    /// APE tag version (for example, 2000 for APEv2).
    pub version: u32,
    /// Declared number of fields.
    pub field_count: u32,
    /// Tag start offset, including a header when one is present.
    pub tag_start: usize,
    /// Whether a header precedes the fields.
    pub has_header: bool,
    /// Parsed tag items.
    pub items: Vec<ApeItem>,
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

fn read_u32_le(bytes: &[u8], offset: usize, reason: &'static str) -> Result<u32, Malformed> {
    let end = offset.checked_add(4).ok_or_else(|| malformed(offset, reason))?;
    let field = bytes.get(offset..end).ok_or_else(|| malformed(bytes.len(), reason))?;
    let word: [u8; 4] = field.try_into().map_err(|_| malformed(offset, reason))?;
    Ok(u32::from_le_bytes(word))
}

fn parse_field(bytes: &[u8], cursor: &mut usize, fields_end: usize) -> Result<ApeItem, Malformed> {
    let value_size = usize::try_from(read_u32_le(bytes, *cursor, "truncated APE field size")?)
        .map_err(|_| malformed(*cursor, "invalid APE field size"))?;
    let flags_offset = cursor
        .checked_add(4)
        .ok_or_else(|| malformed(*cursor, "APE field offset overflow"))?;
    let flags = read_u32_le(bytes, flags_offset, "truncated APE field flags")?;
    *cursor = flags_offset
        .checked_add(4)
        .ok_or_else(|| malformed(flags_offset, "APE field offset overflow"))?;
    if value_size > MAX_FIELD_BYTES {
        return Err(malformed(*cursor, "APE field exceeds its size limit"));
    }

    let key_end_limit = (*cursor).saturating_add(MAX_KEY_BYTES + 1).min(fields_end);
    let key_region = bytes
        .get(*cursor..key_end_limit)
        .ok_or_else(|| malformed(bytes.len(), "truncated APE field key"))?;
    let key_len = key_region
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| malformed(*cursor, "unterminated APE field key"))?;
    if key_len == 0 || key_len > MAX_KEY_BYTES {
        return Err(malformed(*cursor, "invalid APE field key length"));
    }
    let key_bytes = key_region
        .get(..key_len)
        .ok_or_else(|| malformed(*cursor, "truncated APE field key"))?;
    if key_bytes.iter().any(|byte| !(0x20..=0x7e).contains(byte)) {
        return Err(malformed(*cursor, "APE field key is not printable ASCII"));
    }
    let key = String::from_utf8(key_bytes.to_vec()).map_err(|_| malformed(*cursor, "invalid APE field key"))?;
    *cursor = cursor
        .checked_add(key_len + 1)
        .ok_or_else(|| malformed(*cursor, "APE field offset overflow"))?;

    let value_end = cursor
        .checked_add(value_size)
        .ok_or_else(|| malformed(*cursor, "APE field value size overflow"))?;
    if value_end > fields_end {
        return Err(malformed(fields_end, "APE field value exceeds tag data"));
    }
    let value_bytes = bytes
        .get(*cursor..value_end)
        .ok_or_else(|| malformed(bytes.len(), "truncated APE field value"))?;
    let value = if flags & FLAG_IS_BINARY != 0 {
        let filename_end = value_bytes
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| malformed(*cursor, "unterminated APE binary filename"))?;
        let name_bytes = value_bytes
            .get(..filename_end)
            .ok_or_else(|| malformed(*cursor, "truncated APE binary filename"))?;
        if name_bytes.iter().any(|byte| !(0x20..=0x7e).contains(byte)) {
            return Err(malformed(*cursor, "APE binary filename is not printable ASCII"));
        }
        let filename =
            String::from_utf8(name_bytes.to_vec()).map_err(|_| malformed(*cursor, "invalid APE binary filename"))?;
        let data_start = cursor
            .checked_add(filename_end + 1)
            .ok_or_else(|| malformed(*cursor, "APE binary data offset overflow"))?;
        let data_end = value_end;
        // FFmpeg skips a binary item with no payload after its filename but still leaves an empty stream: refused.
        if data_start >= data_end {
            return Err(malformed(*cursor, "APE binary item has no payload"));
        }
        ApeValue::Binary {
            filename,
            data: data_start..data_end,
        }
    } else {
        let text_end = value_bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(value_bytes.len());
        ApeValue::Text(value_bytes.get(..text_end).unwrap_or_default().to_vec())
    };
    *cursor = value_end;
    Ok(ApeItem { key, value })
}

/// Parse an APE tag footer from a complete file.
///
/// No footer returns `Ok(None)`. FFmpeg logs and returns zero for invalid versions, oversized tags, and bad field
/// lists; this parser returns `Malformed` for those conditions as a fallback case.
pub fn parse(bytes: &[u8]) -> Result<Option<ApeTag>, Malformed> {
    if bytes.len() < FOOTER_BYTES {
        return Ok(None);
    }
    let footer_start = bytes
        .len()
        .checked_sub(FOOTER_BYTES)
        .ok_or_else(|| malformed(0, "APE footer offset underflow"))?;
    if bytes.get(footer_start..footer_start + PREAMBLE.len()) != Some(PREAMBLE.as_slice()) {
        return Ok(None);
    }
    let version = read_u32_le(bytes, footer_start + 8, "truncated APE version")?;
    if version > 2000 {
        return Err(malformed(footer_start + 8, "unsupported APE tag version"));
    }
    let tag_bytes_u32 = read_u32_le(bytes, footer_start + 12, "truncated APE tag size")?;
    let tag_bytes = usize::try_from(tag_bytes_u32).map_err(|_| malformed(footer_start + 12, "invalid APE tag size"))?;
    if !(FOOTER_BYTES..=MAX_TAG_BYTES).contains(&tag_bytes) {
        return Err(malformed(footer_start + 12, "APE tag size is out of range"));
    }
    let available = bytes
        .len()
        .checked_sub(FOOTER_BYTES)
        .ok_or_else(|| malformed(0, "APE file size underflow"))?;
    if tag_bytes > available {
        return Err(malformed(footer_start + 12, "APE tag exceeds file bounds"));
    }
    let field_count = read_u32_le(bytes, footer_start + 16, "truncated APE field count")?;
    let field_count_usize =
        usize::try_from(field_count).map_err(|_| malformed(footer_start + 16, "invalid APE field count"))?;
    if field_count_usize > MAX_FIELDS {
        return Err(malformed(footer_start + 16, "APE field count exceeds its limit"));
    }
    let flags = read_u32_le(bytes, footer_start + 20, "truncated APE flags")?;
    if flags & FLAG_IS_HEADER != 0 {
        return Err(malformed(footer_start + 20, "APE footer is marked as a header"));
    }
    let has_header = flags & FLAG_CONTAINS_HEADER != 0;
    let fields_start = bytes
        .len()
        .checked_sub(tag_bytes)
        .ok_or_else(|| malformed(footer_start + 12, "APE fields offset underflow"))?;
    let tag_start = if has_header {
        fields_start
            .checked_sub(FOOTER_BYTES)
            .ok_or_else(|| malformed(fields_start, "APE header offset underflow"))?
    } else {
        fields_start
    };
    if tag_start > fields_start {
        return Err(malformed(tag_start, "invalid APE header range"));
    }

    let mut cursor = fields_start;
    let mut items = Vec::with_capacity(field_count_usize);
    for _ in 0..field_count_usize {
        items.push(parse_field(bytes, &mut cursor, footer_start)?);
    }
    Ok(Some(ApeTag {
        version,
        field_count,
        tag_start,
        has_header,
        items,
    }))
}

/// The APEv2 tag at the end of a file as `ff_ape_parse_tag` makes tags of it: the text items in file order (a repeated key
/// replaces the first). An empty list when the file has no tag. Anything FFmpeg would read differently (a tag it refuses, a
/// binary item that becomes a stream, an empty or non-UTF-8 value, a tag over 1 MiB) is [`Error::Unsupported`] with the reason.
///
/// # Errors
///
/// [`Error::Unsupported`] as described; [`Error::Io`] for a failing source.
pub fn read_tail_tags(source: &mut dyn ByteSource, len: u64) -> crate::malformed::Result<TagList> {
    use crate::malformed::Error;
    let mut tags = TagList::default();
    let footer_len = FOOTER_BYTES as u64;
    if len < footer_len {
        return Ok(tags);
    }
    let mut footer = [0u8; FOOTER_BYTES];
    source.read_exact_at(len - footer_len, &mut footer)?;
    if footer.get(..8) != Some(PREAMBLE.as_slice()) {
        return Ok(tags);
    }
    let tag_bytes = footer
        .get(12..16)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, |b| u64::from(u32::from_le_bytes(b)));
    // `parse` wants the file's end with the footer after the tag, so one more footer's worth is read.
    let span = (tag_bytes + footer_len * 2).min(len);
    if tag_bytes < footer_len || span > (1 << 20) {
        return Err(Error::Unsupported(
            "an APE tag FFmpeg refuses or that is too big to read",
        ));
    }
    let mut tail = vec![0u8; usize::try_from(span).unwrap_or(0)];
    source.read_exact_at(len - span, &mut tail)?;
    let Ok(parsed) = parse(&tail) else {
        return Err(Error::Unsupported("an APE tag FFmpeg refuses"));
    };
    for item in parsed.map(|tag| tag.items).unwrap_or_default() {
        match item.value {
            ApeValue::Text(bytes) => match String::from_utf8(bytes) {
                Ok(value) if !value.is_empty() => tags.set(&item.key, value),
                _ => return Err(Error::Unsupported("an APE item that is empty or not UTF-8")),
            },
            ApeValue::Binary { .. } => {
                return Err(Error::Unsupported("an APE binary item (cover art or attachment)"));
            }
        }
    }
    Ok(tags)
}

#[cfg(test)]
mod tests {
    use super::{ApeValue, parse};
    use proptest::prelude::*;

    const WAVPACK: &[u8] = include_bytes!("../tests/fixtures/wavpack/ape_tagged.wv");

    fn push_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn field(value: &[u8], flags: u32, key: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        push_u32(&mut bytes, u32::try_from(value.len()).unwrap_or(u32::MAX));
        push_u32(&mut bytes, flags);
        bytes.extend_from_slice(key);
        bytes.push(0);
        bytes.extend_from_slice(value);
        bytes
    }

    #[test]
    fn reference_wavpack_tags_match_ffprobe() {
        let parsed = parse(WAVPACK);
        assert!(matches!(parsed, Ok(Some(_))), "{parsed:?}");
        if let Ok(Some(tag)) = parsed {
            assert_eq!(tag.version, 2000);
            assert!(
                tag.items.iter().any(|item| item.key.eq_ignore_ascii_case("title")
                    && item.value == ApeValue::Text(b"APE title".to_vec())),
                "{:?}",
                tag.items
            );
            assert!(
                tag.items.iter().any(|item| item.key.eq_ignore_ascii_case("artist")
                    && item.value == ApeValue::Text(b"APE artist".to_vec())),
                "{:?}",
                tag.items
            );
        }
    }

    #[test]
    fn parses_header_and_binary_cover_range() {
        let mut bytes = Vec::new();
        let mut items = field(b"Song", 0, b"Title");
        items.extend_from_slice(&field(b"image.jpg\0JPEG", 2, b"Cover Art (Front)"));
        bytes.extend_from_slice(b"APETAGEX");
        push_u32(&mut bytes, 2000);
        push_u32(&mut bytes, 32);
        push_u32(&mut bytes, 2);
        push_u32(&mut bytes, (1_u32 << 31) | (1_u32 << 29));
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&items);
        bytes.extend_from_slice(b"APETAGEX");
        push_u32(&mut bytes, 2000);
        push_u32(&mut bytes, u32::try_from(items.len() + 32).unwrap_or(u32::MAX));
        push_u32(&mut bytes, 2);
        push_u32(&mut bytes, 1_u32 << 31);
        bytes.extend_from_slice(&[0; 8]);
        let parsed = parse(&bytes);
        assert!(matches!(parsed, Ok(Some(_))), "{parsed:?}");
        if let Ok(Some(tag)) = parsed {
            assert!(tag.has_header);
            assert_eq!(tag.tag_start, 0);
            assert_eq!(
                tag.items.get(1).map(|item| &item.value),
                Some(&ApeValue::Binary {
                    filename: "image.jpg".to_owned(),
                    data: 86..90
                })
            );
        }
    }

    #[test]
    fn truncated_and_mutated_footers_are_rejected() {
        let shortened = WAVPACK.get(..WAVPACK.len().saturating_sub(1));
        assert!(shortened.is_some_and(|bytes| parse(bytes).is_ok()));
        let mut changed = WAVPACK.to_vec();
        let last_tag_size_byte = changed.len().saturating_sub(32).saturating_add(15);
        if let Some(byte) = changed.get_mut(last_tag_size_byte) {
            *byte = 0xff;
        }
        assert!(parse(&changed).is_err());
    }

    fn tag_with(items: &[u8], count: u32) -> Vec<u8> {
        // FFmpeg needs tag_bytes <= file size - 32, so some audio comes first.
        let mut bytes = vec![0; 32];
        bytes.extend_from_slice(items);
        bytes.extend_from_slice(b"APETAGEX");
        push_u32(&mut bytes, 2000);
        push_u32(&mut bytes, u32::try_from(items.len() + 32).unwrap_or(u32::MAX));
        push_u32(&mut bytes, count);
        push_u32(&mut bytes, 0);
        bytes.extend_from_slice(&[0; 8]);
        bytes
    }

    #[test]
    fn text_value_stops_at_the_first_nul() {
        let parsed = parse(&tag_with(&field(b"One\0Two", 0, b"Artist"), 1));
        assert_eq!(
            parsed
                .ok()
                .flatten()
                .and_then(|tag| tag.items.first().map(|item| item.value.clone())),
            Some(ApeValue::Text(b"One".to_vec()))
        );
    }

    #[test]
    fn key_of_1023_bytes_is_refused_like_ffmpeg() {
        assert!(parse(&tag_with(&field(b"x", 0, &[b'k'; 1022]), 1)).is_ok_and(|tag| tag.is_some()));
        assert!(parse(&tag_with(&field(b"x", 0, &[b'k'; 1023]), 1)).is_err());
    }

    #[test]
    fn binary_item_without_payload_is_refused() {
        assert!(parse(&tag_with(&field(b"cover.jpg\0", 2, b"Cover Art (Front)"), 1)).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_files_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..8192)) {
            let _ = parse(&bytes);
        }
    }
}
