// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported FLAC picture block metadata parsing, 2026-10-26.
// Derived from: ffmpeg/libavformat/flac_picture.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/id3v2.c @ 1041abdc962f

//! Reads FLAC PICTURE metadata while leaving the embedded image bytes in the caller's input buffer.

use crate::malformed::Malformed;

/// FFmpeg's maximum accepted picture data length for the truncation workaround path.
pub const MAX_PICTURE_BYTES: usize = 500 * 1024 * 1024;
const MAX_MIME_BYTES: usize = 63;
const MIN_BLOCK_BYTES: usize = 34;
const PICTURE_TYPES: [&str; 21] = [
    "Other",
    "32x32 pixels 'file icon'",
    "Other file icon",
    "Cover (front)",
    "Cover (back)",
    "Leaflet page",
    "Media (e.g. label side of CD)",
    "Lead artist/lead performer/soloist",
    "Artist/performer",
    "Conductor",
    "Band/Orchestra",
    "Composer",
    "Lyricist/text writer",
    "Recording Location",
    "During recording",
    "During performance",
    "Movie/video screen capture",
    "A bright coloured fish",
    "Illustration",
    "Band/artist logotype",
    "Publisher/Studio logotype",
];

/// The supported metadata and location of one FLAC attached picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlacPicture {
    /// ID3 picture type (0 through 20).
    pub picture_type: u32,
    /// Human-readable picture type name used as the attached-picture `comment` tag.
    pub type_name: &'static str,
    /// MIME type string, such as `image/png`.
    pub mime_type: String,
    /// Optional UTF-8 picture description.
    pub description: Option<String>,
    /// Pixel width from the FLAC picture block.
    pub width: u32,
    /// Pixel height from the FLAC picture block.
    pub height: u32,
    /// Image bit depth from the FLAC picture block.
    pub depth: u32,
    /// Number of indexed colors, or zero when not indexed.
    pub colors: u32,
    /// Offset of the encoded image bytes within the input block.
    pub data_offset: usize,
    /// Encoded image length in bytes.
    pub data_length: usize,
    /// The image data starts with the PNG signature, which overrides the MIME-derived codec in FFmpeg.
    pub png_signature: bool,
}

/// Parse one FLAC PICTURE metadata block. `Ok(None)` represents a MIME type FFmpeg does not attach.
pub fn parse(data: &[u8]) -> Result<Option<FlacPicture>, Malformed> {
    if data.len() < MIN_BLOCK_BYTES {
        return Err(Malformed::new(data.len() as u64, "FLAC picture block is too short"));
    }
    let mut cursor = 0;
    let picture_type = read_u32(data, &mut cursor)?;
    let type_name = PICTURE_TYPES
        .get(usize::try_from(picture_type).unwrap_or(usize::MAX))
        .copied()
        .ok_or(Malformed::new(0, "invalid FLAC picture type"))?;
    let mime_length = read_u32(data, &mut cursor)?;
    let mime_length =
        usize::try_from(mime_length).map_err(|_| Malformed::new(cursor as u64, "MIME length out of range"))?;
    if mime_length == 0 || mime_length > MAX_MIME_BYTES {
        return Err(Malformed::new(cursor as u64, "invalid FLAC picture MIME length"));
    }
    let minimum_tail = 24usize
        .checked_add(mime_length)
        .ok_or(Malformed::new(cursor as u64, "MIME length overflow"))?;
    if data.len().saturating_sub(cursor) < minimum_tail {
        return Err(Malformed::new(data.len() as u64, "FLAC picture metadata is truncated"));
    }
    let mime_bytes = take(data, &mut cursor, mime_length)?;
    let mime_bytes = nul_terminated(mime_bytes);
    let mime_type = std::str::from_utf8(mime_bytes)
        .map_err(|_| Malformed::new((cursor - mime_length) as u64, "FLAC picture MIME is not ASCII"))?
        .to_owned();
    if !supported_mime(&mime_type) {
        return Ok(None);
    }

    let description_length = usize::try_from(read_u32(data, &mut cursor)?)
        .map_err(|_| Malformed::new(cursor as u64, "description length out of range"))?;
    if data.len().saturating_sub(cursor) < 20 || description_length > data.len().saturating_sub(cursor + 20) {
        return Err(Malformed::new(
            data.len() as u64,
            "FLAC picture description is truncated",
        ));
    }
    let description_bytes = take(data, &mut cursor, description_length)?;
    let description_bytes = nul_terminated(description_bytes);
    let description = if description_bytes.is_empty() {
        None
    } else {
        Some(
            std::str::from_utf8(description_bytes)
                .map_err(|_| {
                    Malformed::new(
                        (cursor - description_length) as u64,
                        "FLAC picture description is not UTF-8",
                    )
                })?
                .to_owned(),
        )
    };
    let width = read_u32(data, &mut cursor)?;
    let height = read_u32(data, &mut cursor)?;
    let depth = read_u32(data, &mut cursor)?;
    let colors = read_u32(data, &mut cursor)?;
    let declared_length = usize::try_from(read_u32(data, &mut cursor)?)
        .map_err(|_| Malformed::new(cursor as u64, "picture data length out of range"))?;
    let available = data.len().saturating_sub(cursor);
    if declared_length == 0 || declared_length > MAX_PICTURE_BYTES || declared_length > available {
        return Err(Malformed::new(cursor as u64, "invalid or truncated FLAC picture data"));
    }
    let signature = data.get(cursor..cursor.saturating_add(8)) == Some(b"\x89PNG\r\n\x1a\n");
    Ok(Some(FlacPicture {
        picture_type,
        type_name,
        mime_type,
        description,
        width,
        height,
        depth,
        colors,
        data_offset: cursor,
        data_length: declared_length,
        png_signature: signature,
    }))
}

fn supported_mime(mime: &str) -> bool {
    matches!(
        mime,
        "image/gif"
            | "image/jpeg"
            | "image/jpg"
            | "image/png"
            | "image/tiff"
            | "image/bmp"
            | "image/webp"
            | "JPG"
            | "PNG"
    )
}

fn nul_terminated(bytes: &[u8]) -> &[u8] {
    bytes
        .get(..bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len()))
        .unwrap_or_default()
}

fn take<'a>(data: &'a [u8], cursor: &mut usize, length: usize) -> Result<&'a [u8], Malformed> {
    let end = cursor
        .checked_add(length)
        .ok_or(Malformed::new(*cursor as u64, "FLAC picture offset overflow"))?;
    let bytes = data
        .get(*cursor..end)
        .ok_or(Malformed::new(*cursor as u64, "truncated FLAC picture field"))?;
    *cursor = end;
    Ok(bytes)
}

fn read_u32(data: &[u8], cursor: &mut usize) -> Result<u32, Malformed> {
    let bytes = take(data, cursor, 4)?;
    let raw: [u8; 4] = bytes
        .try_into()
        .map_err(|_| Malformed::new(*cursor as u64, "truncated FLAC picture integer"))?;
    Ok(u32::from_be_bytes(raw))
}

#[cfg(test)]
mod tests {
    use super::parse;

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/flac/flac_png_cover.flac");

    fn fixture_block() -> &'static [u8] {
        let marker = FIXTURE
            .windows(4)
            .position(|window| window == b"fLaC")
            .expect("FLAC marker");
        let mut cursor = marker + 4;
        while let Some(header) = FIXTURE.get(cursor) {
            let kind = *header & 0x7f;
            let size_bytes = FIXTURE.get(cursor + 1..cursor + 4).expect("metadata block length");
            let size =
                (usize::from(size_bytes[0]) << 16) | (usize::from(size_bytes[1]) << 8) | usize::from(size_bytes[2]);
            let start = cursor + 4;
            let end = start + size;
            if kind == 6 {
                return FIXTURE.get(start..end).expect("picture block");
            }
            cursor = end;
        }
        panic!("FLAC picture block not found");
    }

    fn picture(mime: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for value in [3_u32, u32::try_from(mime.len()).expect("short MIME")] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(mime);
        bytes.extend_from_slice(&0_u32.to_be_bytes());
        for value in [32_u32, 32, 24, 0, u32::try_from(data.len()).expect("small image")] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn png_fixture_metadata_matches_ffprobe_attached_picture() {
        let bytes = fixture_block();
        let parsed = parse(bytes).expect("picture metadata").expect("supported MIME");
        assert_eq!(parsed.picture_type, 0);
        assert_eq!(parsed.type_name, "Other");
        assert_eq!(parsed.mime_type, "image/png");
        assert_eq!(parsed.width, 32);
        assert_eq!(parsed.height, 32);
        assert_eq!(parsed.depth, 24);
        assert_eq!(parsed.colors, 0);
        assert!(parsed.description.is_none());
        assert!(parsed.png_signature);
        assert_eq!(parsed.data_length, 603);
        assert!(
            bytes
                .get(parsed.data_offset..parsed.data_offset + parsed.data_length)
                .is_some()
        );
    }

    #[test]
    fn rejects_invalid_type_lengths_and_unknown_mime() {
        let mut invalid = picture(b"image/png", b"1234");
        invalid[..4].copy_from_slice(&21_u32.to_be_bytes());
        assert!(parse(&invalid).is_err());
        let mut short = picture(b"image/png", b"1234");
        short[7] = 0;
        assert!(parse(&short).is_err());
        assert!(
            parse(&picture(b"image/x-unknown", b"1234"))
                .expect("unknown MIME ignored")
                .is_none()
        );
    }

    #[test]
    fn rejects_truncated_picture_data() {
        let valid = picture(b"image/png", b"\x89PNG\r\n\x1a\nDATA");
        for length in 0..valid.len() {
            assert!(parse(valid.get(..length).unwrap_or_default()).is_err());
        }
        let mut truncated = valid.clone();
        if let Some(byte) = truncated.get_mut(40) {
            *byte = 200;
        }
        assert!(parse(&truncated).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_picture_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..1024)) {
            let _ = parse(&bytes);
        }
    }
}
