// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported ID3 attached-picture parsing, 2026-10-29.
// Derived from: ffmpeg/libavformat/id3v2.c @ 1041abdc962f

//! Parses attached-picture frames from ID3v2.2, ID3v2.3, and ID3v2.4 tags.

use crate::malformed::Malformed;

/// Maximum picture data accepted from one attached-picture frame.
pub const MAX_PICTURE_BYTES: usize = 16 * 1024 * 1024;

/// One decoded ID3 attached picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedPicture {
    /// MIME type resolved through FFmpeg's ID3 picture MIME table.
    pub mime_type: &'static str,
    /// ID3 picture type byte; invalid values map to type zero, as in FFmpeg.
    pub picture_type: u8,
    /// Text description with trailing spaces removed.
    pub description: String,
    /// Encoded picture bytes.
    pub data: Vec<u8>,
}

/// Parse every APIC/PIC frame in a bounded ID3v2 tag.
///
/// Where FFmpeg skips one bad picture (unknown MIME, bad description) and keeps the rest, this returns an error for
/// the whole tag, so the caller falls back instead of guessing.
pub fn parse_tag(tag: &[u8]) -> Result<Vec<AttachedPicture>, Malformed> {
    if tag.get(3) == Some(&2) {
        return parse_v22_tag(tag);
    }
    let frames = crate::id3v2::frames(tag).map_err(|_| Malformed::new(0, "invalid ID3 tag for APIC"))?;
    let mut pictures = Vec::new();
    for frame in frames {
        if frame.id == "APIC" {
            if let Some(picture) = parse_frame("APIC", frame.payload)? {
                pictures.push(picture);
            }
        }
    }
    Ok(pictures)
}

/// Parse one APIC (v2.3/v2.4) or PIC (v2.2) frame payload.
pub fn parse_frame(frame_id: &str, payload: &[u8]) -> Result<Option<AttachedPicture>, Malformed> {
    let is_v22 = frame_id == "PIC";
    if !is_v22 && frame_id != "APIC" {
        return Ok(None);
    }
    let minimum = if is_v22 { 6 } else { 4 };
    if payload.len() <= minimum {
        return Err(Malformed::new(
            u64::try_from(payload.len()).unwrap_or(u64::MAX),
            "truncated ID3 APIC frame",
        ));
    }
    let encoding = *payload
        .first()
        .ok_or(Malformed::new(0, "truncated ID3 APIC encoding"))?;
    let (mime_type, position) = if is_v22 {
        let raw = payload
            .get(1..4)
            .ok_or(Malformed::new(1, "truncated ID3 PIC image format"))?;
        let format = std::str::from_utf8(raw).map_err(|_| Malformed::new(1, "invalid ID3 PIC image format"))?;
        // FFmpeg compares the three bytes case-insensitively against the whole MIME table.
        let mime = resolve_mime(format).ok_or(Malformed::new(1, "unsupported ID3 PIC image format"))?;
        (mime, 4)
    } else {
        let mime_bytes = payload.get(1..).ok_or(Malformed::new(1, "truncated ID3 APIC MIME"))?;
        let mime_end = mime_bytes.iter().position(|byte| *byte == 0).ok_or(Malformed::new(
            u64::try_from(payload.len()).unwrap_or(u64::MAX),
            "unterminated ID3 APIC MIME",
        ))?;
        let mime_slice = mime_bytes
            .get(..mime_end)
            .ok_or(Malformed::new(1, "invalid ID3 APIC MIME bounds"))?;
        let mime_text = std::str::from_utf8(mime_slice).map_err(|_| Malformed::new(1, "invalid ID3 APIC MIME"))?;
        let mime = resolve_mime(mime_text).ok_or(Malformed::new(1, "unsupported ID3 APIC MIME"))?;
        let next = 1usize
            .checked_add(mime_end)
            .and_then(|value| value.checked_add(1))
            .ok_or(Malformed::new(1, "ID3 APIC MIME bounds overflow"))?;
        (mime, next)
    };
    let picture_type = *payload.get(position).ok_or(Malformed::new(
        u64::try_from(payload.len()).unwrap_or(u64::MAX),
        "truncated ID3 APIC picture type",
    ))?;
    let desc_start = position
        .checked_add(1)
        .ok_or(Malformed::new(position as u64, "ID3 APIC offset overflow"))?;
    let description_and_data = payload.get(desc_start..).ok_or(Malformed::new(
        u64::try_from(payload.len()).unwrap_or(u64::MAX),
        "truncated ID3 APIC description",
    ))?;
    let (description, used) = decode_terminated(encoding, description_and_data)?;
    let data_start = desc_start
        .checked_add(used)
        .ok_or(Malformed::new(desc_start as u64, "ID3 APIC data offset overflow"))?;
    let data = payload.get(data_start..).ok_or(Malformed::new(
        u64::try_from(payload.len()).unwrap_or(u64::MAX),
        "truncated ID3 APIC image data",
    ))?;
    if data.is_empty() {
        return Err(Malformed::new(
            u64::try_from(data_start).unwrap_or(u64::MAX),
            "empty ID3 APIC image data",
        ));
    }
    if data.len() > MAX_PICTURE_BYTES {
        return Err(Malformed::new(
            u64::try_from(data_start).unwrap_or(u64::MAX),
            "ID3 APIC image exceeds limit",
        ));
    }
    let mut description = description;
    while description.ends_with(' ') {
        description.pop();
    }
    Ok(Some(AttachedPicture {
        mime_type,
        picture_type: if picture_type < 21 { picture_type } else { 0 },
        description,
        data: data.to_vec(),
    }))
}

fn resolve_mime(value: &str) -> Option<&'static str> {
    if value.eq_ignore_ascii_case("image/gif") {
        Some("image/gif")
    } else if value.eq_ignore_ascii_case("image/jpeg")
        || value.eq_ignore_ascii_case("image/jpg")
        || value.eq_ignore_ascii_case("JPG")
    {
        Some("image/jpeg")
    } else if value.eq_ignore_ascii_case("image/png") || value.eq_ignore_ascii_case("PNG") {
        Some("image/png")
    } else if value.eq_ignore_ascii_case("image/tiff") {
        Some("image/tiff")
    } else if value.eq_ignore_ascii_case("image/bmp") {
        Some("image/bmp")
    } else if value.eq_ignore_ascii_case("image/webp") {
        Some("image/webp")
    } else {
        None
    }
}

fn decode_terminated(encoding: u8, bytes: &[u8]) -> Result<(String, usize), Malformed> {
    match encoding {
        0 | 3 => {
            let length = bytes.iter().position(|byte| *byte == 0).ok_or(Malformed::new(
                u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                "unterminated ID3 APIC description",
            ))?;
            let text = bytes
                .get(..length)
                .ok_or(Malformed::new(0, "invalid ID3 APIC description bounds"))?;
            let decoded = if encoding == 0 {
                text.iter().copied().map(char::from).collect()
            } else {
                std::str::from_utf8(text)
                    .map_err(|_| Malformed::new(0, "invalid UTF-8 in ID3 APIC description"))?
                    .to_owned()
            };
            Ok((
                decoded,
                length
                    .checked_add(1)
                    .ok_or(Malformed::new(0, "ID3 APIC description overflow"))?,
            ))
        }
        1 | 2 => {
            let (little_endian, start): (bool, usize) = if encoding == 1 {
                match bytes.get(..2).ok_or(Malformed::new(0, "truncated ID3 APIC BOM"))? {
                    [0xff, 0xfe] => (true, 2),
                    [0xfe, 0xff] => (false, 2),
                    // FFmpeg's `decode_str`: a zero BOM is an empty string without a BOM.
                    [0x00, 0x00] => return Ok((String::new(), 2)),
                    _ => return Err(Malformed::new(0, "invalid ID3 APIC BOM")),
                }
            } else {
                (false, 0)
            };
            let mut units = Vec::new();
            let mut position = start;
            loop {
                let end = position
                    .checked_add(2)
                    .ok_or(Malformed::new(0, "ID3 APIC UTF-16 offset overflow"))?;
                let pair = bytes.get(position..end).ok_or(Malformed::new(
                    u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                    "unterminated ID3 APIC UTF-16 description",
                ))?;
                let raw: [u8; 2] = pair
                    .try_into()
                    .map_err(|_| Malformed::new(position as u64, "invalid ID3 APIC UTF-16 unit"))?;
                let unit = if little_endian {
                    u16::from_le_bytes(raw)
                } else {
                    u16::from_be_bytes(raw)
                };
                position = end;
                if unit == 0 {
                    break;
                }
                units.push(unit);
            }
            let decoded = String::from_utf16(&units)
                .map_err(|_| Malformed::new(start as u64, "invalid UTF-16 in ID3 APIC description"))?;
            Ok((decoded, position))
        }
        _ => Err(Malformed::new(0, "unsupported ID3 APIC text encoding")),
    }
}

fn parse_v22_tag(tag: &[u8]) -> Result<Vec<AttachedPicture>, Malformed> {
    if tag.get(..3) != Some(b"ID3") || tag.len() < 10 || tag.get(3) != Some(&2) {
        return Err(Malformed::new(0, "invalid ID3v2.2 tag header"));
    }
    // FFmpeg skips a v2.2 tag with the compression flag (0x40) and removes unsynchronisation (0x80) before
    // reading frames; neither is modelled here, so such tags are refused and the caller falls back.
    if tag.get(5).is_some_and(|flags| flags & 0xc0 != 0) {
        return Err(Malformed::new(
            5,
            "ID3v2.2 compression or unsynchronisation not supported",
        ));
    }
    let size_bytes = tag.get(6..10).ok_or(Malformed::new(6, "truncated ID3v2.2 size"))?;
    let size = size_bytes
        .iter()
        .try_fold(0usize, |total, byte| {
            total.checked_mul(128)?.checked_add(usize::from(*byte))
        })
        .ok_or(Malformed::new(6, "ID3v2.2 size overflow"))?;
    if size > crate::id3v2::MAX_TAG_SIZE {
        return Err(Malformed::new(6, "ID3v2.2 tag exceeds limit"));
    }
    let end = 10usize
        .checked_add(size)
        .ok_or(Malformed::new(6, "ID3v2.2 end overflow"))?;
    let body = tag.get(10..end).ok_or(Malformed::new(
        u64::try_from(tag.len()).unwrap_or(u64::MAX),
        "truncated ID3v2.2 body",
    ))?;
    let mut position = 0usize;
    let mut pictures = Vec::new();
    while position < body.len() {
        let header_end = position
            .checked_add(6)
            .ok_or(Malformed::new(10, "ID3v2.2 frame offset overflow"))?;
        let header = body.get(position..header_end).ok_or(Malformed::new(
            u64::try_from(10 + position).unwrap_or(u64::MAX),
            "truncated ID3v2.2 frame header",
        ))?;
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let id = std::str::from_utf8(
            header
                .get(..3)
                .ok_or(Malformed::new(10, "truncated ID3v2.2 frame id"))?,
        )
        .map_err(|_| {
            Malformed::new(
                u64::try_from(10 + position).unwrap_or(u64::MAX),
                "invalid ID3v2.2 frame id",
            )
        })?;
        let size_bytes = header
            .get(3..6)
            .ok_or(Malformed::new(10, "truncated ID3v2.2 frame size"))?;
        let frame_size = size_bytes
            .iter()
            .try_fold(0usize, |total, byte| {
                total.checked_mul(256)?.checked_add(usize::from(*byte))
            })
            .ok_or(Malformed::new(
                u64::try_from(10 + position + 3).unwrap_or(u64::MAX),
                "ID3v2.2 frame size overflow",
            ))?;
        let frame_start = header_end;
        let frame_end = frame_start
            .checked_add(frame_size)
            .ok_or(Malformed::new(10, "ID3v2.2 frame bounds overflow"))?;
        let frame = body.get(frame_start..frame_end).ok_or(Malformed::new(
            u64::try_from(10 + frame_start).unwrap_or(u64::MAX),
            "truncated ID3v2.2 frame",
        ))?;
        if id == "PIC" {
            if let Some(picture) = parse_frame("PIC", frame)? {
                pictures.push(picture);
            }
        }
        position = frame_end;
    }
    Ok(pictures)
}

#[cfg(test)]
mod tests {
    use super::{AttachedPicture, parse_frame, parse_tag};

    #[test]
    fn v22_tag_with_unsync_or_compression_is_refused() {
        let mut tag = b"ID3\x02\x00\x80\x00\x00\x00\x00".to_vec();
        assert!(super::parse_tag(&tag).is_err());
        if let Some(flags) = tag.get_mut(5) {
            *flags = 0x40;
        }
        assert!(super::parse_tag(&tag).is_err());
    }

    #[test]
    fn lowercase_v22_format_and_zero_bom_match_ffmpeg() {
        let frame = [1_u8, b'j', b'p', b'g', 3, 0, 0, 0xff, 0xd8];
        let picture = super::parse_frame("PIC", &frame).ok().flatten();
        assert_eq!(picture.as_ref().map(|p| p.mime_type), Some("image/jpeg"));
        assert_eq!(picture.as_ref().map(|p| p.description.as_str()), Some(""));
        assert_eq!(picture.map(|p| p.data), Some(vec![0xff, 0xd8]));
    }

    #[test]
    fn parses_apic_mime_type_description_picture_type_and_data() {
        let payload = [
            0, b'i', b'm', b'a', b'g', b'e', b'/', b'p', b'n', b'g', 0, 3, b'c', b'o', b'v', b'e', b'r', 0, 1, 2, 3,
        ];
        assert_eq!(
            parse_frame("APIC", &payload).expect("valid APIC"),
            Some(AttachedPicture {
                mime_type: "image/png",
                picture_type: 3,
                description: "cover".to_owned(),
                data: vec![1, 2, 3],
            })
        );
    }

    #[test]
    fn parses_v22_pic_image_format_and_invalid_type_fallback() {
        let payload = [0, b'J', b'P', b'G', 99, b'x', 0, 4, 5];
        let picture = parse_frame("PIC", &payload).expect("valid PIC").expect("picture");
        assert_eq!(picture.mime_type, "image/jpeg");
        assert_eq!(picture.picture_type, 0);
        assert_eq!(picture.description, "x");
        assert_eq!(picture.data, [4, 5]);
    }

    #[test]
    fn parse_tag_reuses_id3_frame_reader() {
        let payload = [
            0, b'i', b'm', b'a', b'g', b'e', b'/', b'p', b'n', b'g', 0, 3, 0, 1, 2, 3,
        ];
        let mut tag = vec![b'I', b'D', b'3', 4, 0, 0, 0, 0, 0, 26];
        tag.extend_from_slice(b"APIC");
        tag.extend_from_slice(&[0, 0, 0, 16, 0, 0]);
        tag.extend_from_slice(&payload);
        assert_eq!(parse_tag(&tag).expect("valid ID3 APIC").len(), 1);
    }

    #[test]
    fn truncated_or_mutated_apic_is_rejected() {
        let payload = [
            0, b'i', b'm', b'a', b'g', b'e', b'/', b'p', b'n', b'g', 0, 3, b'x', 0, 1,
        ];
        for end in 0..payload.len() {
            assert!(parse_frame("APIC", &payload[..end]).is_err());
        }
        let mut no_mime_end = payload;
        no_mime_end[10] = b'x';
        assert!(parse_frame("APIC", &no_mime_end).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_apic_payloads_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = parse_frame("APIC", &bytes);
            let _ = parse_tag(&bytes);
        }
    }
}
