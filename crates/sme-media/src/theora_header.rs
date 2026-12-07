// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005  Matthieu CASTET, Alex Beregszaszi
// Copyright (C) 2003-2004 The FFmpeg project
// Copyright (C) 2019 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported Theora identification metadata parsing; decoder-side fields
//, 2026-10-30.
// Derived from: ffmpeg/libavformat/oggparsetheora.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/vp3.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/imgutils.c @ 1041abdc962f

// MIT license notice from oggparsetheora.c:
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
// documentation files (the "Software"), to deal in the Software without restriction, including without limitation
// the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and
// to permit persons to whom the Software is furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all copies or substantial portions
// of the Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
// BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
// IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
// IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE
// OR OTHER DEALINGS IN THE SOFTWARE.

//! Reads width, height, frame rate, and sample aspect ratio from a Theora identification header ([`parse`], what the Ogg
//! demuxer sets), and what the Theora decoder makes of the same header ([`decoder_fields`]): coded and visible
//! size, crop offsets, pixel format, colour fields, reduced frame rate and sample aspect ratio, keyframe granule shift.
//! `ffprobe` prints the decoder's fields because it opens the decoder; a header the decoder refuses gives
//! [`Malformed`] here and no such fields there.

use crate::malformed::Malformed;
use crate::probe::Rational;

const THEORA_HEADER_PREFIX: &[u8; 7] = b"\x80theora";
const THEORA_MIN_VERSION: u32 = 0x03_01_00;
const THEORA_VERSION_3_2: u32 = 0x03_02_00;
const THEORA_VERSION_3_4: u32 = 0x03_04_00;

/// Metadata parsed from a Theora identification header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TheoraHeader {
    /// Theora bitstream version as a 24-bit integer.
    pub version: u32,
    /// Visible picture width in pixels, including the version-aware crop adjustment.
    pub width: u32,
    /// Visible picture height in pixels, including the version-aware crop adjustment.
    pub height: u32,
    /// Frame-rate numerator (`r_frame_rate` numerator).
    pub frame_rate_num: u32,
    /// Frame-rate denominator (`r_frame_rate` denominator).
    pub frame_rate_den: u32,
    /// Sample-aspect-ratio numerator.
    pub aspect_num: u32,
    /// Sample-aspect-ratio denominator.
    pub aspect_den: u32,
}

fn malformed(offset: u64, reason: &'static str) -> Malformed {
    Malformed::new(offset, reason)
}

fn read_bits(bytes: &[u8], cursor: &mut usize, count: u8) -> Result<u32, Malformed> {
    let start = *cursor;
    let end = start.checked_add(usize::from(count)).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "Theora bit offset overflow",
        )
    })?;
    let total_bits = bytes.len().checked_mul(8).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "Theora header size overflow",
        )
    })?;
    if end > total_bits {
        return Err(malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated Theora identification header",
        ));
    }
    let mut value = 0_u32;
    for bit_position in start..end {
        let byte_index = bit_position / 8;
        let bit_index = 7 - (bit_position % 8);
        let bit = bytes.get(byte_index).copied().ok_or_else(|| {
            malformed(
                u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                "truncated Theora header",
            )
        })? >> bit_index
            & 1;
        value = (value << 1) | u32::from(bit);
    }
    *cursor = end;
    Ok(value)
}

fn skip_bits(bytes: &[u8], cursor: &mut usize, count: usize) -> Result<(), Malformed> {
    let end = cursor.checked_add(count).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "Theora bit offset overflow",
        )
    })?;
    let total_bits = bytes.len().checked_mul(8).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "Theora header size overflow",
        )
    })?;
    if end > total_bits {
        return Err(malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated Theora identification header",
        ));
    }
    *cursor = end;
    Ok(())
}

/// Parse Theora identification-header fields used by FFmpeg's Ogg demuxer.
pub fn parse(bytes: &[u8]) -> Result<TheoraHeader, Malformed> {
    if bytes.get(..7) != Some(THEORA_HEADER_PREFIX.as_slice()) {
        return Err(malformed(0, "invalid Theora identification signature"));
    }
    let mut cursor = 56;
    let version = read_bits(bytes, &mut cursor, 24)?;
    if version < THEORA_MIN_VERSION {
        return Err(malformed(7, "unsupported Theora version"));
    }
    let macro_width = read_bits(bytes, &mut cursor, 16)? << 4;
    let macro_height = read_bits(bytes, &mut cursor, 16)? << 4;
    if version >= THEORA_VERSION_3_4 {
        skip_bits(bytes, &mut cursor, 100)?;
    }
    let mut width = macro_width;
    let mut height = macro_height;
    if version >= THEORA_VERSION_3_2 {
        let picture_width = read_bits(bytes, &mut cursor, 24)?;
        let picture_height = read_bits(bytes, &mut cursor, 24)?;
        if picture_width <= macro_width && picture_width > macro_width.saturating_sub(16) {
            width = picture_width;
        }
        if picture_height <= macro_height && picture_height > macro_height.saturating_sub(16) {
            height = picture_height;
        }
        skip_bits(bytes, &mut cursor, 16)?;
    }

    let timebase_den = read_bits(bytes, &mut cursor, 32)?;
    let timebase_num = read_bits(bytes, &mut cursor, 32)?;
    let (frame_rate_num, frame_rate_den) = if timebase_num > 0 && timebase_den > 0 {
        (timebase_den, timebase_num)
    } else {
        (25, 1)
    };
    let aspect_num = read_bits(bytes, &mut cursor, 24)?;
    let aspect_den = read_bits(bytes, &mut cursor, 24)?;

    Ok(TheoraHeader {
        version,
        width,
        height,
        frame_rate_num,
        frame_rate_den,
        aspect_num,
        aspect_den,
    })
}

/// Smallest identification packet the decoder accepts: its 7-byte signature plus the 206 bits `theora_decode_header`
/// insists on (`get_bits_left(gb) < 206`).
const DECODER_MIN_BITS_AFTER_SIGNATURE: usize = 206;
/// Longest side of a reduced fraction `av_reduce(.., 1 << 30)` keeps exactly.
const REDUCE_MAX: u64 = 1 << 30;
/// Smallest visible width the decoder takes, and the largest margin of the coded size over the visible size.
/// The threshold `oggparsetheora.c` writes as `0x304000` for the extra 2 bits before the granule shift.
const DEMUXER_GRANULE_SKIP_VERSION: u32 = 0x30_40_00;
const MIN_VISIBLE_WIDTH: u32 = 18;
const MAX_CROP_MARGIN: u32 = 512;

/// Pixel format of a Theora stream (`theora_pix_fmts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TheoraPixelFormat {
    /// `yuv420p`.
    Yuv420p,
    /// `yuv422p`.
    Yuv422p,
    /// `yuv444p`.
    Yuv444p,
}

impl TheoraPixelFormat {
    /// The name `ffprobe` prints.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Yuv420p => "yuv420p",
            Self::Yuv422p => "yuv422p",
            Self::Yuv444p => "yuv444p",
        }
    }
}

/// What the Theora decoder takes from the identification header (`theora_decode_header`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TheoraDecoderFields {
    /// Bitstream version (a version 0 reads as 1, like the decoder).
    pub version: u32,
    /// Width of the coded frame (a multiple of 16): `coded_width`.
    pub coded_width: u32,
    /// Height of the coded frame: `coded_height`.
    pub coded_height: u32,
    /// Visible width: `width` (equal to the coded width before version 3.2.0).
    pub width: u32,
    /// Visible height: `height`.
    pub height: u32,
    /// Crop offset from the left edge.
    pub offset_x: u32,
    /// Crop offset from the top edge (the header counts from the bottom).
    pub offset_y: u32,
    /// Images are upside down relative to VP3 (versions before 3.2.0).
    pub flipped_image: bool,
    /// Pixel format.
    pub pixel_format: TheoraPixelFormat,
    /// The header's colour space code (0 unspecified, 1 Rec. 470M, 2 Rec. 470BG, others unknown).
    pub colorspace: u8,
    /// `color_primaries` as `ffprobe` names it, set for colour spaces 1 and 2.
    pub color_primaries: Option<&'static str>,
    /// `color_space`, set for colour spaces 1 and 2.
    pub color_space: Option<&'static str>,
    /// `color_transfer`, set for colour spaces 1 and 2.
    pub color_transfer: Option<&'static str>,
    /// The decoder's `framerate` (the header's rate reduced), `None` when the header has none or the reduced fraction
    /// does not fit 30 bits (FFmpeg then approximates; not modelled).
    pub frame_rate: Option<Rational>,
    /// The sample aspect ratio reduced, `None` when the header has none.
    pub sample_aspect_ratio: Option<Rational>,
    /// Keyframe granule shift (the 5 bits `oggparsetheora.c` reads as `gpshift`).
    pub keyframe_granule_shift: u8,
}

/// MSB-first bit reader that returns zeros past the end, like FFmpeg's reader on a padded buffer.
struct Bits<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Bits<'_> {
    fn get(&mut self, count: usize) -> u32 {
        let mut value = 0_u32;
        for _ in 0..count {
            let byte = self.bytes.get(self.position / 8).copied().unwrap_or(0);
            let bit = (byte >> (7 - self.position % 8)) & 1;
            value = (value << 1) | u32::from(bit);
            self.position = self.position.saturating_add(1);
        }
        value
    }

    fn skip(&mut self, count: usize) {
        self.position = self.position.saturating_add(count);
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

/// `av_reduce(.., 1 << 30)` when the exact reduced fraction fits, else `None`.
fn reduce(num: u32, den: u32) -> Option<Rational> {
    let divisor = gcd(u64::from(num), u64::from(den));
    let (num, den) = (u64::from(num) / divisor, u64::from(den) / divisor);
    (num <= REDUCE_MAX && den <= REDUCE_MAX).then_some(Rational { num, den })
}

/// `av_image_check_size` with no pixel format: width and height non-zero, and the padded line (`8 * w + 1024` bits)
/// and the padded picture (`line * (h + 128)`) below `INT_MAX`.
fn image_size_ok(width: u32, height: u32) -> bool {
    let line = 8 * u64::from(width) + 128 * 8;
    width != 0
        && height != 0
        && width <= i32::MAX.unsigned_abs()
        && height <= i32::MAX.unsigned_abs()
        && line < i32::MAX.unsigned_abs().into()
        && line * (u64::from(height) + 128) < i32::MAX.unsigned_abs().into()
}

/// Reads an identification packet (starting with `\x80theora`) the way the Theora decoder does.
///
/// # Errors
///
/// [`Malformed`] when the decoder refuses the header: fewer than 206 bits after the signature, a coded or visible size
/// that fails its checks (visible width under 18, crop outside the coded frame or more than 512 pixels from it), a
/// negative frame rate, or pixel format code 1.
pub fn decoder_fields(bytes: &[u8]) -> Result<TheoraDecoderFields, Malformed> {
    if bytes.get(..THEORA_HEADER_PREFIX.len()) != Some(THEORA_HEADER_PREFIX.as_slice()) {
        return Err(malformed(0, "invalid Theora identification signature"));
    }
    let bits_after_signature = bytes.len().saturating_sub(THEORA_HEADER_PREFIX.len()).saturating_mul(8);
    if bits_after_signature < DECODER_MIN_BITS_AFTER_SIGNATURE {
        return Err(malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "Theora header too short",
        ));
    }
    let mut bits = Bits {
        bytes,
        position: THEORA_HEADER_PREFIX.len() * 8,
    };
    let version = match bits.get(24) {
        0 => 1,
        version => version,
    };
    let flipped_image = version < THEORA_VERSION_3_2;
    let coded_width = bits.get(16) << 4;
    let coded_height = bits.get(16) << 4;
    let (mut width, mut height, mut offset_x, mut offset_y) = (coded_width, coded_height, 0_u32, 0_u32);
    if version >= THEORA_VERSION_3_2 {
        width = bits.get(24);
        height = bits.get(24);
        offset_x = bits.get(8);
        offset_y = bits.get(8);
    }
    if !image_size_ok(width, height)
        || width + offset_x > coded_width
        || height + offset_y > coded_height
        || width + MAX_CROP_MARGIN < coded_width
        || height + MAX_CROP_MARGIN < coded_height
        || width < MIN_VISIBLE_WIDTH
    {
        return Err(malformed(7, "invalid Theora frame dimensions"));
    }
    let rate_num = bits.get(32);
    let rate_den = bits.get(32);
    let mut frame_rate = None;
    if rate_num != 0 && rate_den != 0 {
        // The decoder stores both as `int`: a value of 2^31 or more is negative.
        if rate_num > i32::MAX.unsigned_abs() || rate_den > i32::MAX.unsigned_abs() {
            return Err(malformed(7, "invalid Theora frame rate"));
        }
        frame_rate = reduce(rate_num, rate_den);
    }
    let aspect_num = bits.get(24);
    let aspect_den = bits.get(24);
    let sample_aspect_ratio = if aspect_num != 0 && aspect_den != 0 {
        reduce(aspect_num, aspect_den)
    } else {
        None
    };
    // `oggparsetheora.c` reads the granule shift here: after 38 bits from version 3.2.0, 40 from "3.4.0" as it spells the
    // threshold (`0x304000`, which no real stream has), else straight away.
    // The demuxer also skips 100 bits after the size from version 3.4.0, which the decoder does not.
    let mut shift_bits = Bits {
        bytes,
        position: bits.position,
    };
    if version >= THEORA_VERSION_3_4 {
        shift_bits.skip(100);
    }
    if version >= THEORA_VERSION_3_2 {
        shift_bits.skip(38);
    }
    if version >= DEMUXER_GRANULE_SKIP_VERSION {
        shift_bits.skip(2);
    }
    let keyframe_granule_shift = u8::try_from(shift_bits.get(5)).unwrap_or(0);
    if version < THEORA_VERSION_3_2 {
        bits.skip(5);
    }
    let colorspace = u8::try_from(bits.get(8)).unwrap_or(0);
    bits.skip(24 + 6);
    let mut pixel_format = TheoraPixelFormat::Yuv420p;
    if version >= THEORA_VERSION_3_2 {
        bits.skip(5);
        pixel_format = match bits.get(2) {
            0 => TheoraPixelFormat::Yuv420p,
            2 => TheoraPixelFormat::Yuv422p,
            3 => TheoraPixelFormat::Yuv444p,
            _ => return Err(malformed(7, "invalid Theora pixel format")),
        };
    }
    let (color_primaries, color_space, color_transfer) = match colorspace {
        1 => (Some("bt470m"), Some("bt470bg"), Some("bt709")),
        2 => (Some("bt470bg"), Some("bt470bg"), Some("bt709")),
        _ => (None, None, None),
    };
    Ok(TheoraDecoderFields {
        version,
        coded_width,
        coded_height,
        width,
        height,
        offset_x,
        // The header counts the offset from the bottom.
        offset_y: coded_height - height - offset_y,
        flipped_image,
        pixel_format,
        colorspace,
        color_primaries,
        color_space,
        color_transfer,
        frame_rate,
        sample_aspect_ratio,
        keyframe_granule_shift,
    })
}

/// Validates the Theora setup packet (`\x82theora`, third header packet) as FFmpeg's `theora_decode_tables`
/// (`libavcodec/vp3.c`) does when `version >= 0x030200` (`0x030200` and later). Older streams stop before parsing the
/// setup packet in `theora_decode_init`.
#[must_use]
pub fn setup_tables_valid(bytes: &[u8], version: u32) -> bool {
    if !bytes.starts_with(b"\x82theora") {
        return false;
    }
    if version < THEORA_VERSION_3_2 {
        return true;
    }
    let mut bits = Bits {
        bytes,
        position: THEORA_HEADER_PREFIX.len() * 8,
    };
    let loop_filter_bits = usize::try_from(bits.get(3)).unwrap_or(0);
    if loop_filter_bits > 0 {
        bits.skip(64 * loop_filter_bits);
    }
    let ac_bits = usize::try_from(bits.get(4) + 1).unwrap_or(1);
    bits.skip(64 * ac_bits);
    let dc_bits = usize::try_from(bits.get(4) + 1).unwrap_or(1);
    bits.skip(64 * dc_bits);

    let matrices = bits.get(9) + 1;
    if matrices > 384 {
        return false;
    }
    bits.skip(usize::try_from(matrices).unwrap_or(0) * 64 * 8);

    let matrix_index_bits = usize::try_from((matrices - 1).checked_ilog2().unwrap_or(0) + 1).unwrap_or(1);
    for inter in 0..=1 {
        for plane in 0..=2 {
            let mut newqr = 1;
            if inter != 0 || plane > 0 {
                newqr = bits.get(1);
            }
            if newqr == 0 {
                if inter != 0 {
                    let _ = bits.get(1);
                }
            } else {
                let mut qi = 0_u32;
                loop {
                    if bits.get(matrix_index_bits) >= matrices {
                        return false;
                    }
                    if qi >= 63 {
                        break;
                    }
                    let size_bits = usize::try_from((63 - qi).checked_ilog2().unwrap_or(0) + 1).unwrap_or(1);
                    let run = bits.get(size_bits) + 1;
                    qi = qi.saturating_add(run);
                }
                if qi > 63 {
                    return false;
                }
            }
        }
    }

    for _ in 0..80 {
        if !huffman_tree_valid(&mut bits) {
            return false;
        }
    }
    true
}

/// Iterative port of `read_huffman_tree` (`libavcodec/vp3.c`), bounding depth at 31 and leaves at 32.
fn huffman_tree_valid(bits: &mut Bits<'_>) -> bool {
    let mut stack = [0_u8; 64];
    let mut sp = 1_usize;
    let mut entries = 0_u8;
    while let Some(next_sp) = sp.checked_sub(1) {
        sp = next_sp;
        let Some(&depth) = stack.get(sp) else {
            return false;
        };
        if bits.get(1) != 0 {
            if entries >= 32 {
                return false;
            }
            bits.skip(5);
            entries += 1;
        } else {
            if depth >= 31 {
                return false;
            }
            let child = depth + 1;
            let Some(right) = stack.get_mut(sp) else {
                return false;
            };
            *right = child;
            sp += 1;
            let Some(left) = stack.get_mut(sp) else {
                return false;
            };
            *left = child;
            sp += 1;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{THEORA_HEADER_PREFIX, TheoraHeader, decoder_fields, parse, setup_tables_valid};

    const OGG_THEORA: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_theora.ogg");

    fn identification_header(bytes: &[u8]) -> &[u8] {
        let offset = bytes
            .windows(THEORA_HEADER_PREFIX.len())
            .position(|window| window == THEORA_HEADER_PREFIX)
            .expect("Theora identification packet exists");
        bytes.get(offset..).expect("header begins within the fixture")
    }

    #[test]
    fn fixture_fields_match_ffprobe() {
        assert_eq!(
            parse(identification_header(OGG_THEORA)).expect("valid fixture header"),
            TheoraHeader {
                version: 0x03_02_01,
                width: 64,
                height: 36,
                frame_rate_num: 10,
                frame_rate_den: 1,
                aspect_num: 1,
                aspect_den: 1,
            }
        );
    }

    #[test]
    fn truncated_and_mutated_headers_are_rejected() {
        let header = identification_header(OGG_THEORA);
        for length in 0..31 {
            assert!(parse(header.get(..length).expect("valid prefix")).is_err());
        }
        for (offset, value) in [(0, 0), (7, 0), (8, 0)] {
            let mut mutated = header.to_vec();
            if let Some(byte) = mutated.get_mut(offset) {
                *byte = value;
            }
            assert!(parse(&mutated).is_err());
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }

    #[test]
    fn decoder_fields_of_the_fixture_match_ffprobe() {
        let fields = decoder_fields(identification_header(OGG_THEORA)).expect("valid fixture header");
        assert_eq!((fields.coded_width, fields.coded_height), (64, 48));
        assert_eq!((fields.width, fields.height), (64, 36));
        assert_eq!((fields.offset_x, fields.offset_y), (0, 0));
        assert_eq!(fields.pixel_format.name(), "yuv420p");
        assert_eq!(fields.keyframe_granule_shift, 6);
        assert_eq!(fields.color_primaries, None);
    }

    #[test]
    fn decoder_refuses_what_the_reference_refuses() {
        let header = identification_header(OGG_THEORA);
        assert!(decoder_fields(header.get(..20).expect("prefix")).is_err());
        assert!(decoder_fields(b"\x80theorX").is_err());
        let mut bad_format = header.to_vec();
        if let Some(byte) = bad_format.get_mut(41) {
            *byte = (*byte & !0x18) | 0x08;
        }
        assert!(decoder_fields(&bad_format).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_decoder_headers_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let mut data = THEORA_HEADER_PREFIX.to_vec();
            data.extend(bytes);
            let _ = decoder_fields(&data);
        }
    }

    #[test]
    fn setup_table_validation_matches_fixture_and_rejects_corruption() {
        let mut offset = 0usize;
        let mut setup = Vec::new();
        while offset < OGG_THEORA.len() {
            let page = crate::ogg_page::parse_page(&OGG_THEORA[offset..]).expect("page");
            if let Some(pos) = page.body.windows(7).position(|w| w == b"\x82theora") {
                // In this fixture the setup packet sits on its own segment run to the end of its page body.
                let seg_end = page
                    .segments
                    .iter()
                    .scan(0usize, |acc, &s| {
                        *acc += usize::from(s);
                        Some((*acc, s < 255))
                    })
                    .find(|&(end, done)| done && end > pos)
                    .map_or(page.body.len(), |(end, _)| end);
                setup.extend_from_slice(&page.body[pos..seg_end]);
                break;
            }
            offset += page.page_len;
        }
        assert!(setup.starts_with(b"\x82theora"));
        assert!(setup_tables_valid(&setup, 0x03_02_01));
        assert!(!setup_tables_valid(b"\x82theorX", 0x03_02_01));
        assert!(setup_tables_valid(b"\x82theora", 0x03_01_00));
        // Truncated setup packet hits Huffman tree overflow (>31 bits of zeros).
        assert!(!setup_tables_valid(&setup[..30], 0x03_02_01));
        // Mutating the base matrices count to >384 fails validation.
        let mut bad_matrices = setup.clone();
        // Set every byte after loop/ac/dc bit tables; flipping a whole section triggers Huffman/matrix failure.
        for b in bad_matrices.get_mut(7..).into_iter().flatten() {
            *b = 0xff;
        }
        assert!(!setup_tables_valid(&bad_matrices, 0x03_02_01));
    }
}
