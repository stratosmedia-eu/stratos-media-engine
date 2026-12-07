// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported PNG IHDR and pixel format fields, 2026-10-30.
// Derived from: ffmpeg/libavcodec/pngdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/imgutils.c @ 1041abdc962f

//! Reads PNG image dimensions, interlace and the pixel format selected from IHDR and pre-IDAT transparency.

use crate::limits::{MAX_BOXES, MAX_METADATA_BOX_SIZE};
use crate::malformed::Malformed;

const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
// FFmpeg's av_image_check_size requires stride * (height + 128) to fit in signed 32-bit buffer limits.
const MAX_IMAGE_BUFFER_BYTES: u64 = 2_147_483_647;

/// Fields selected by FFmpeg's PNG decoder before it decodes the first image data chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PngHeader {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// PNG sample depth.
    pub bit_depth: u8,
    /// PNG colour-type code.
    pub color_type: u8,
    /// Whether the image uses Adam7 interlacing.
    pub interlaced: bool,
    /// FFmpeg pixel-format name selected from the image fields.
    pub pixel_format: &'static str,
}

/// Parse the PNG header and chunks through the first IDAT; the compressed image data need not be present.
/// APNG input, unsupported transparency combinations and malformed palette layouts return Malformed.
pub fn parse(data: &[u8]) -> Result<PngHeader, Malformed> {
    let mut cursor = Cursor { data, position: 0 };
    if cursor.take(8)? != SIGNATURE {
        return Err(cursor.bad("invalid PNG signature"));
    }
    if cursor.be32()? != 13 || cursor.take(4)? != b"IHDR" {
        return Err(cursor.bad("PNG must start with a 13-byte IHDR"));
    }
    let width = cursor.be32()?;
    let height = cursor.be32()?;
    let bit_depth = cursor.byte()?;
    let color_type = cursor.byte()?;
    let compression = cursor.byte()?;
    let filter = cursor.byte()?;
    let interlace = cursor.byte()?;
    cursor.skip(4)?; // IHDR CRC (FFmpeg checks it only when CRC error recognition is enabled).
    check_image_size(width, height, &cursor)?;
    validate_depth(bit_depth, color_type, &cursor)?;
    if compression != 0 || filter != 0 || interlace > 1 {
        return Err(cursor.bad("unsupported PNG IHDR method"));
    }

    let (mut palette, mut transparency) = (false, false);
    for count in 1..MAX_BOXES {
        let length = cursor.be32()?;
        let kind = cursor.fourcc()?;
        if kind == *b"IDAT" {
            if color_type == 3 && !palette {
                return Err(cursor.bad("indexed PNG is missing its palette"));
            }
            return Ok(PngHeader {
                width,
                height,
                bit_depth,
                color_type,
                interlaced: interlace != 0,
                pixel_format: pixel_format(bit_depth, color_type, transparency, &cursor)?,
            });
        }
        if kind == *b"acTL" {
            return Err(cursor.bad("APNG pixel formats are not modeled"));
        }
        if u64::from(length) > MAX_METADATA_BOX_SIZE {
            return Err(cursor.bad("PNG metadata chunk exceeds limit"));
        }
        let payload_length = usize::try_from(length).map_err(|_| cursor.bad("PNG chunk size out of range"))?;
        cursor.skip(payload_length)?;
        cursor.skip(4)?;
        match &kind {
            b"IHDR" => return Err(cursor.bad("multiple PNG IHDR chunks")),
            b"PLTE" => {
                if palette || payload_length == 0 || payload_length > 768 || payload_length % 3 != 0 {
                    return Err(cursor.bad("invalid PNG palette chunk"));
                }
                palette = true;
            }
            b"tRNS" => {
                if transparency || !valid_trns(color_type, bit_depth, payload_length, palette) {
                    return Err(cursor.bad("invalid PNG transparency chunk"));
                }
                transparency = true;
            }
            b"IEND" => return Err(cursor.bad("PNG ended before IDAT")),
            _ => {}
        }
        if count + 1 == MAX_BOXES {
            return Err(cursor.bad("PNG header chunk count exceeds limit"));
        }
    }
    Err(cursor.bad("PNG header chunk count exceeds limit"))
}

fn check_image_size(width: u32, height: u32, cursor: &Cursor<'_>) -> Result<(), Malformed> {
    let stride = u64::from(width)
        .checked_mul(8)
        .and_then(|n| n.checked_add(1024))
        .ok_or_else(|| cursor.bad("PNG image size overflow"))?;
    let rows = u64::from(height)
        .checked_add(128)
        .ok_or_else(|| cursor.bad("PNG image size overflow"))?;
    let allocation = stride
        .checked_mul(rows)
        .ok_or_else(|| cursor.bad("PNG image size overflow"))?;
    if width == 0 || height == 0 || stride >= MAX_IMAGE_BUFFER_BYTES || allocation >= MAX_IMAGE_BUFFER_BYTES {
        return Err(cursor.bad("invalid PNG image size"));
    }
    Ok(())
}

fn validate_depth(depth: u8, color: u8, cursor: &Cursor<'_>) -> Result<(), Malformed> {
    let valid = match color {
        0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
        2 | 4 | 6 => matches!(depth, 8 | 16),
        3 => matches!(depth, 1 | 2 | 4 | 8),
        _ => false,
    };
    if !valid {
        return Err(cursor.bad("invalid PNG bit depth or colour type"));
    }
    Ok(())
}

fn valid_trns(color: u8, depth: u8, length: usize, palette: bool) -> bool {
    match color {
        0 => length == 2 && depth != 1,
        2 => length == 6,
        3 => palette && length <= 256,
        _ => false,
    }
}

fn pixel_format(depth: u8, color: u8, transparency: bool, cursor: &Cursor<'_>) -> Result<&'static str, Malformed> {
    let format = match (color, depth) {
        (0, 1) => "monob",
        (0, 2 | 4 | 8) => "gray",
        (0, 16) => "gray16be",
        (2, 8) => "rgb24",
        (2, 16) => "rgb48be",
        (3, 1 | 2 | 4 | 8) => "pal8",
        (4, 8) => "ya8",
        (4, 16) => "ya16be",
        (6, 8) => "rgba",
        (6, 16) => "rgba64be",
        _ => return Err(cursor.bad("unsupported PNG pixel format")),
    };
    if !transparency || color == 3 {
        return Ok(format);
    }
    match color {
        0 => Ok(if depth == 16 { "ya16be" } else { "ya8" }),
        2 => Ok(if depth == 16 { "rgba64be" } else { "rgba" }),
        _ => Err(cursor.bad("unsupported PNG transparency pixel format")),
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn fourcc(&mut self) -> Result<[u8; 4], Malformed> {
        let offset = self.position;
        <[u8; 4]>::try_from(self.take(4)?)
            .map_err(|_| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "truncated PNG chunk type"))
    }

    fn take(&mut self, count: usize) -> Result<&[u8], Malformed> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| self.bad("PNG offset overflow"))?;
        let bytes = self
            .data
            .get(self.position..end)
            .ok_or_else(|| self.bad("truncated PNG header"))?;
        self.position = end;
        Ok(bytes)
    }

    fn skip(&mut self, count: usize) -> Result<(), Malformed> {
        self.take(count).map(|_| ())
    }

    fn byte(&mut self) -> Result<u8, Malformed> {
        self.take(1)?
            .first()
            .copied()
            .ok_or_else(|| self.bad("truncated PNG byte"))
    }

    fn be32(&mut self) -> Result<u32, Malformed> {
        let offset = self.position;
        let raw = <[u8; 4]>::try_from(self.take(4)?)
            .map_err(|_| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "truncated PNG integer"))?;
        Ok(u32::from_be_bytes(raw))
    }

    fn bad(&self, reason: &'static str) -> Malformed {
        Malformed::new(u64::try_from(self.position).unwrap_or(u64::MAX), reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_pngs_match_ffprobe_dimensions_and_pixel_formats() {
        let cases: [(&[u8], &str); 6] = [
            (include_bytes!("../tests/fixtures/png/gray.png").as_slice(), "gray"),
            (include_bytes!("../tests/fixtures/png/ya8.png").as_slice(), "ya8"),
            (include_bytes!("../tests/fixtures/png/rgb24.png").as_slice(), "rgb24"),
            (include_bytes!("../tests/fixtures/png/rgba.png").as_slice(), "rgba"),
            (
                include_bytes!("../tests/fixtures/png/rgb48be.png").as_slice(),
                "rgb48be",
            ),
            (include_bytes!("../tests/fixtures/png/pal8.png").as_slice(), "pal8"),
        ];
        for (bytes, expected_format) in cases {
            let header = parse(bytes).expect("reference PNG header");
            assert_eq!((header.width, header.height), (8, 8));
            assert_eq!(header.pixel_format, expected_format);
        }
    }

    #[test]
    fn transparency_changes_only_the_formats_ffmpeg_changes() {
        assert_eq!(pixel_format(8, 0, true, &Cursor { data: &[], position: 0 }), Ok("ya8"));
        assert_eq!(
            pixel_format(16, 2, true, &Cursor { data: &[], position: 0 }),
            Ok("rgba64be")
        );
        assert_eq!(pixel_format(8, 3, true, &Cursor { data: &[], position: 0 }), Ok("pal8"));
        assert!(pixel_format(8, 6, true, &Cursor { data: &[], position: 0 }).is_err());
    }

    #[test]
    fn truncated_ihdr_is_malformed() {
        let bytes = include_bytes!("../tests/fixtures/png/gray.png");
        assert!(parse(&bytes[..20]).is_err());
    }

    #[test]
    fn truncation_and_single_byte_mutations_never_panic() {
        let bytes = include_bytes!("../tests/fixtures/png/gray.png");
        for end in 0..bytes.len() {
            let _ = parse(&bytes[..end]);
        }
        for index in 0..bytes.len() {
            let mut changed = bytes.to_vec();
            changed[index] ^= 0x80;
            let _ = parse(&changed);
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_png_prefixes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&data);
        }
    }
}
