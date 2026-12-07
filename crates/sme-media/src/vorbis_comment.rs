// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005 Michael Ahlberg, Måns Rullgård
// Copyright (c) 2009 James Darnley
// Copyright (c) Stratos Contributors. Modified: ported Vorbis comment parsing, 2026-10-26.
// Derived from: ffmpeg/libavformat/oggparsevorbis.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/vorbiscomment.c @ 1041abdc962f
//
// The parsing is from oggparsevorbis.c (MIT, notice below); the key conversion table is vorbiscomment.c's
// (LGPL-2.1-or-later), so the combined file is LGPL-2.1-or-later.
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
// documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
// rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to
// permit persons to whom the Software is furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
// Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
// LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT
// SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF
// CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

//! Parses Xiph/Vorbis vendor and comment fields from the comment packet body.

use crate::malformed::Malformed;
use crate::tag_list::TagList;

/// Maximum total comment packet body accepted by this parser.
pub const MAX_COMMENT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of comment entries processed from one packet.
pub const MAX_COMMENT_COUNT: usize = 1024;
/// Maximum vendor or comment string length accepted, in bytes.
pub const MAX_COMMENT_LENGTH: usize = 1 << 20;

/// Vorbis comment vendor and the metadata entries FFmpeg would place in the stream dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VorbisComments {
    /// Encoder/application string preceding the user comments.
    pub vendor: String,
    /// Normalized tags in insertion order, with duplicate values appended using `;`.
    pub tags: TagList,
}

/// Parse the little-endian vendor length, vendor bytes, entry count, and length-prefixed comments.
/// `METADATA_BLOCK_PICTURE` remains a raw value as specified by this task.
pub fn parse(data: &[u8]) -> Result<VorbisComments, Malformed> {
    if data.len() > MAX_COMMENT_BYTES {
        return Err(Malformed::new(0, "Vorbis comment packet exceeds limit"));
    }
    if data.len() < 8 {
        return Err(Malformed::new(data.len() as u64, "truncated Vorbis comment header"));
    }
    let mut cursor = 0;
    let vendor_len = read_len(data, &mut cursor)?;
    if vendor_len > MAX_COMMENT_LENGTH {
        return Err(Malformed::new(0, "Vorbis vendor string exceeds limit"));
    }
    let vendor = text(take(data, &mut cursor, vendor_len)?, cursor as u64)?;
    let declared_count = read_len(data, &mut cursor)?;
    let mut tags = TagList::default();
    if declared_count > MAX_COMMENT_COUNT {
        tags.complete = false;
        return Ok(VorbisComments { vendor, tags });
    }
    let mut complete = true;
    for _ in 0..declared_count {
        let length = match read_len(data, &mut cursor) {
            Ok(length) => length,
            Err(_) => {
                complete = false;
                break;
            }
        };
        if length > MAX_COMMENT_LENGTH {
            complete = false;
            break;
        }
        let raw = match take(data, &mut cursor, length) {
            Ok(raw) => raw,
            Err(_) => {
                complete = false;
                break;
            }
        };
        add_comment(&mut tags, raw)?;
    }
    if cursor != data.len() {
        complete = false;
    }
    tags.complete = complete;
    convert_keys(&mut tags);
    Ok(VorbisComments { vendor, tags })
}

fn convert_keys(tags: &mut TagList) {
    for (key, _) in &mut tags.entries {
        let converted = if key.eq_ignore_ascii_case("ALBUMARTIST") {
            Some("album_artist")
        } else if key.eq_ignore_ascii_case("TRACKNUMBER") {
            Some("track")
        } else if key.eq_ignore_ascii_case("DISCNUMBER") {
            Some("disc")
        } else if key.eq_ignore_ascii_case("DESCRIPTION") {
            Some("comment")
        } else {
            None
        };
        if let Some(name) = converted {
            *key = name.to_owned();
        }
    }
}

fn add_comment(tags: &mut TagList, raw: &[u8]) -> Result<(), Malformed> {
    let Some(split) = raw.iter().position(|byte| *byte == b'=') else {
        return Ok(());
    };
    let key_bytes = raw.get(..split).unwrap_or_default();
    let value_bytes = raw.get(split.saturating_add(1)..).unwrap_or_default();
    let key_bytes = nul_terminated(key_bytes);
    let value_bytes = nul_terminated(value_bytes);
    if key_bytes.is_empty() || value_bytes.is_empty() {
        return Ok(());
    }
    let key = text(key_bytes, 0)?;
    let value = text(value_bytes, 0)?;
    if let Some((_, previous)) = tags
        .entries
        .iter_mut()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(&key))
    {
        previous.push(';');
        previous.push_str(&value);
    } else {
        tags.set(&key, value);
    }
    Ok(())
}

fn nul_terminated(bytes: &[u8]) -> &[u8] {
    bytes
        .get(..bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len()))
        .unwrap_or_default()
}

fn read_len(data: &[u8], cursor: &mut usize) -> Result<usize, Malformed> {
    let raw = take(data, cursor, 4)?;
    let bytes: [u8; 4] = raw
        .try_into()
        .map_err(|_| Malformed::new(*cursor as u64, "truncated Vorbis length"))?;
    usize::try_from(u32::from_le_bytes(bytes)).map_err(|_| Malformed::new(*cursor as u64, "Vorbis length out of range"))
}

fn take<'a>(data: &'a [u8], cursor: &mut usize, length: usize) -> Result<&'a [u8], Malformed> {
    let end = cursor
        .checked_add(length)
        .ok_or(Malformed::new(*cursor as u64, "Vorbis comment offset overflow"))?;
    let value = data
        .get(*cursor..end)
        .ok_or(Malformed::new(*cursor as u64, "truncated Vorbis comment field"))?;
    *cursor = end;
    Ok(value)
}

fn text(bytes: &[u8], offset: u64) -> Result<String, Malformed> {
    String::from_utf8(bytes.to_vec()).map_err(|_| Malformed::new(offset, "Vorbis comment field is not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::{MAX_COMMENT_COUNT, MAX_COMMENT_LENGTH, parse};

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis.ogg");

    fn comment_packet() -> &'static [u8] {
        let signature = FIXTURE
            .windows(7)
            .position(|bytes| bytes == b"\x03vorbis")
            .expect("comment packet");
        let body = FIXTURE.get(signature + 7..).expect("comment body");
        let vendor_len = usize::try_from(u32::from_le_bytes(
            body.get(..4).expect("vendor length").try_into().expect("four bytes"),
        ))
        .expect("vendor size");
        let count_offset = 4 + vendor_len;
        let count = usize::try_from(u32::from_le_bytes(
            body.get(count_offset..count_offset + 4)
                .expect("comment count")
                .try_into()
                .expect("four bytes"),
        ))
        .expect("comment count");
        let mut end = count_offset + 4;
        for _ in 0..count {
            let length = usize::try_from(u32::from_le_bytes(
                body.get(end..end + 4)
                    .expect("comment length")
                    .try_into()
                    .expect("four bytes"),
            ))
            .expect("comment size");
            end += 4 + length;
        }
        body.get(..end).expect("complete comment packet")
    }

    fn build(vendor: &[u8], comments: &[&[u8]]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        bytes.extend_from_slice(vendor);
        bytes.extend_from_slice(&(comments.len() as u32).to_le_bytes());
        for comment in comments {
            bytes.extend_from_slice(&(comment.len() as u32).to_le_bytes());
            bytes.extend_from_slice(comment);
        }
        bytes
    }

    #[test]
    fn fixture_vendor_and_encoder_comment_match_ffprobe() {
        let parsed = parse(comment_packet()).expect("valid Vorbis comment packet");
        assert_eq!(parsed.vendor, "Lavf62.12.103");
        assert_eq!(
            parsed.tags.entries,
            [("encoder".to_owned(), "Lavc62.28.103 libvorbis".to_owned())]
        );
        assert!(parsed.tags.complete);
    }

    #[test]
    fn key_rules_ignore_invalid_fields_append_duplicates_and_keep_picture_raw() {
        let input = build(
            b"vendor",
            &[
                b"=ignored",
                b"empty=",
                b"broken",
                b"TITLE=first",
                b"title=second=tail",
                b"METADATA_BLOCK_PICTURE=BAUG",
            ],
        );
        let parsed = parse(&input).expect("hand-built Vorbis comments");
        assert_eq!(
            parsed.tags.entries,
            [
                ("TITLE".to_owned(), "first;second=tail".to_owned()),
                ("METADATA_BLOCK_PICTURE".to_owned(), "BAUG".to_owned()),
            ]
        );
    }

    #[test]
    fn maps_vorbis_comment_aliases_after_parsing() {
        let input = build(
            b"vendor",
            &[
                b"TRACKNUMBER=4",
                b"DESCRIPTION=note",
                b"DISCNUMBER=2",
                b"ALBUMARTIST=Band",
            ],
        );
        let parsed = parse(&input).expect("hand-built aliases");
        assert_eq!(
            parsed.tags.entries,
            [
                ("track".to_owned(), "4".to_owned()),
                ("comment".to_owned(), "note".to_owned()),
                ("disc".to_owned(), "2".to_owned()),
                ("album_artist".to_owned(), "Band".to_owned()),
            ]
        );
    }

    #[test]
    fn truncations_and_limits_do_not_panic() {
        let valid = build(b"v", &[b"a=b"]);
        for length in 0..valid.len() {
            let _ = parse(valid.get(..length).unwrap_or_default());
        }
        let count = u32::try_from(MAX_COMMENT_COUNT + 1).expect("test count").to_le_bytes();
        let mut too_many = Vec::from(1_u32.to_le_bytes());
        too_many.push(b'v');
        too_many.extend_from_slice(&count);
        assert!(!parse(&too_many).expect("bounded entry count").tags.complete);
        let huge = build(b"v", &[&vec![b'x'; MAX_COMMENT_LENGTH + 1]]);
        assert!(!parse(&huge).expect("oversized comment skipped").tags.complete);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_comment_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&bytes);
        }
    }
}
