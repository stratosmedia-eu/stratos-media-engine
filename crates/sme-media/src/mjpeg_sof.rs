// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001 Fabrice Bellard
// Copyright (c) 2003 Alex Beregszaszi
// Copyright (c) 2003-2004 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: parse bounded MJPEG SOF fields, 2026-10-29.
// Derived from: ffmpeg/libavcodec/mjpegdec.c @ 1041abdc962f
//
//! Reads dimensions, precision, sampling and common pixel format from a JPEG frame.

use crate::malformed::Malformed;

const JPEG_SIGNATURE: &[u8; 2] = b"\xff\xd8";
const MAX_JPEG_BYTES: usize = 64 * 1024;
const MAX_COMPONENTS: usize = 4;

/// Chroma or luma sample factor from a JPEG frame component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SamplingFactor {
    /// Horizontal factor in the JPEG frame header.
    pub horizontal: u8,
    /// Vertical factor in the JPEG frame header.
    pub vertical: u8,
}

/// Range selected by FFmpeg's MJPEG decoder for the modeled pixel formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorRange {
    /// Full-range JPEG samples.
    Full,
    /// FFmpeg does not set a range for this pixel format.
    Unspecified,
}

/// The modeled fields parsed from the first supported JPEG Start Of Frame marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MjpegSof {
    /// Sample precision in bits per component.
    pub bits_per_sample: u8,
    /// Frame width in pixels.
    pub width: u16,
    /// Frame height in pixels.
    pub height: u16,
    /// Number of components in the SOF marker.
    pub component_count: u8,
    /// Sampling factors in component order.
    pub sampling: Vec<SamplingFactor>,
    /// FFmpeg pixel format name for the modeled gray and YUV layouts.
    pub pixel_format: &'static str,
    /// FFmpeg color range for the selected format.
    pub color_range: ColorRange,
    /// `ffprobe`'s `profile` for the SOF marker (`mjpeg_decode_frame`: `Baseline`, `Sequential` or `Progressive`).
    pub profile: &'static str,
    /// The pixel density of a JFIF APP0 segment before the SOF, which the decoder uses as the sample aspect ratio
    /// (`mjpeg_decode_app`); `None` without a JFIF segment or when either density is zero.
    pub jfif_aspect: Option<(u16, u16)>,
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

fn be_u16(bytes: &[u8], offset: usize, reason: &'static str) -> Result<u16, Malformed> {
    let end = offset.checked_add(2).ok_or_else(|| malformed(offset, reason))?;
    let value = bytes.get(offset..end).ok_or_else(|| malformed(bytes.len(), reason))?;
    let pair: [u8; 2] = value.try_into().map_err(|_| malformed(offset, reason))?;
    Ok(u16::from_be_bytes(pair))
}

fn is_sof(marker: u8) -> bool {
    matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf)
}

/// Equivalent bounded marker search to FFmpeg's `ff_mjpeg_find_marker`.
fn find_marker(bytes: &[u8], cursor: &mut usize) -> Option<(u8, usize)> {
    while *cursor < bytes.len() {
        let tail = bytes.get(*cursor..)?;
        let relative = tail.iter().position(|byte| *byte == 0xff)?;
        let mut position = cursor.checked_add(relative)?.checked_add(1)?;
        while position < bytes.len() {
            let marker = *bytes.get(position)?;
            position = position.checked_add(1)?;
            if marker == 0xff {
                continue;
            }
            *cursor = position;
            if (0xc0..=0xfe).contains(&marker) {
                return Some((marker, position));
            }
            break;
        }
        *cursor = position;
    }
    None
}

fn modeled_format(bits: u8, factors: &[SamplingFactor]) -> Result<(&'static str, ColorRange), Malformed> {
    // Only 8-bit samples: above 8 bits several of these layouts are `unk_pixfmt` in FFmpeg's `ff_mjpeg_decode_sof`.
    if bits != 8 {
        return Err(malformed(0, "JPEG sample precision other than 8 bits is not modelled"));
    }
    if factors.len() == 1
        && factors
            .first()
            .is_some_and(|sample| sample.horizontal == 1 && sample.vertical == 1)
    {
        return Ok(("gray", ColorRange::Unspecified));
    }
    let first = factors
        .first()
        .ok_or_else(|| malformed(0, "JPEG frame has no components"))?;
    if factors.len() != 3 || factors.get(1) != factors.get(2) {
        return Err(malformed(0, "unsupported JPEG component sampling layout"));
    }
    let chroma = factors
        .get(1)
        .ok_or_else(|| malformed(0, "unsupported JPEG component sampling layout"))?;
    // The `pix_fmt_id` cases of `ff_mjpeg_decode_sof` for YCbCr without `CS=ITU601`: 0x22111100, 0x21111100,
    // 0x22121100, 0x11111100 and 0x12121100. Other layouts fall back.
    let pixel_format = match ((first.horizontal, first.vertical), (chroma.horizontal, chroma.vertical)) {
        ((2, 2), (1, 1)) => "yuvj420p",
        ((2, 1), (1, 1)) | ((2, 2), (1, 2)) => "yuvj422p",
        ((1, 1), (1, 1)) | ((1, 2), (1, 2)) => "yuvj444p",
        _ => return Err(malformed(0, "unsupported JPEG sampling factors")),
    };
    Ok((pixel_format, ColorRange::Full))
}

/// Parse the first modeled SOF marker in a complete JPEG frame.
///
/// FFmpeg logs and continues for pixel layouts it does not model here; this parser returns `Malformed` as a
/// fallback case instead of interpreting those layouts as one of the common gray or YUV formats. Also refused,
/// because FFmpeg names them differently: SOF types other than baseline, extended and progressive (lossless SOF3
/// can mean RGB), an Adobe APP14 segment (`adobe_transform`), component ids `R`, `G`, `B` (GBRP), and the
/// `CS=ITU601` comment (FFmpeg then names `yuv420p` and friends, limited range).
pub fn parse(bytes: &[u8]) -> Result<MjpegSof, Malformed> {
    if bytes.len() < 2 || bytes.len() > MAX_JPEG_BYTES || bytes.get(..2) != Some(JPEG_SIGNATURE.as_slice()) {
        return Err(malformed(0, "invalid or oversized JPEG frame"));
    }
    let mut cursor = 2_usize;
    let mut jfif_aspect = None;
    while let Some((marker, marker_end)) = find_marker(bytes, &mut cursor) {
        if is_sof(marker) {
            if !matches!(marker, 0xc0..=0xc2) {
                return Err(malformed(marker_end, "JPEG SOF type not modelled"));
            }
            let segment_size = usize::from(be_u16(bytes, marker_end, "truncated JPEG SOF segment length")?);
            if segment_size < 8 {
                return Err(malformed(marker_end, "short JPEG SOF segment"));
            }
            let segment_end = marker_end
                .checked_add(segment_size)
                .ok_or_else(|| malformed(marker_end, "JPEG SOF size overflow"))?;
            let segment = bytes
                .get(marker_end..segment_end)
                .ok_or_else(|| malformed(bytes.len(), "truncated JPEG SOF segment"))?;
            let bits_per_sample = *segment
                .get(2)
                .ok_or_else(|| malformed(marker_end, "truncated JPEG precision"))?;
            if !(1..=16).contains(&bits_per_sample) {
                return Err(malformed(marker_end + 2, "invalid JPEG sample precision"));
            }
            let height = be_u16(segment, 3, "truncated JPEG height")?;
            let width = be_u16(segment, 5, "truncated JPEG width")?;
            let component_count = *segment
                .get(7)
                .ok_or_else(|| malformed(marker_end + 7, "truncated JPEG component count"))?;
            let count = usize::from(component_count);
            if count == 0 || count > MAX_COMPONENTS {
                return Err(malformed(marker_end + 7, "invalid JPEG component count"));
            }
            let expected_len = 8_usize
                .checked_add(
                    count
                        .checked_mul(3)
                        .ok_or_else(|| malformed(marker_end, "JPEG component size overflow"))?,
                )
                .ok_or_else(|| malformed(marker_end, "JPEG SOF size overflow"))?;
            if segment_size != expected_len {
                return Err(malformed(marker_end, "JPEG SOF component length mismatch"));
            }
            if width == 0 || height == 0 {
                return Err(malformed(marker_end + 3, "zero JPEG dimensions"));
            }
            let mut sampling = Vec::with_capacity(count);
            for index in 0..count {
                let factor_offset = 8_usize
                    .checked_add(
                        index
                            .checked_mul(3)
                            .ok_or_else(|| malformed(marker_end, "JPEG component offset overflow"))?,
                    )
                    .ok_or_else(|| malformed(marker_end, "JPEG component offset overflow"))?;
                let packed = *segment
                    .get(factor_offset + 1)
                    .ok_or_else(|| malformed(marker_end + factor_offset + 1, "truncated JPEG sampling factor"))?;
                let horizontal = packed >> 4;
                let vertical = packed & 0x0f;
                if horizontal == 0 || vertical == 0 || horizontal > 4 || vertical > 4 {
                    return Err(malformed(
                        marker_end + factor_offset + 1,
                        "invalid JPEG sampling factor",
                    ));
                }
                let quant_index = *segment
                    .get(factor_offset + 2)
                    .ok_or_else(|| malformed(marker_end + factor_offset + 2, "truncated JPEG quantization index"))?;
                if quant_index >= 4 {
                    return Err(malformed(
                        marker_end + factor_offset + 2,
                        "invalid JPEG quantization index",
                    ));
                }
                sampling.push(SamplingFactor { horizontal, vertical });
            }
            let ids = [8_usize, 11, 14].map(|offset| segment.get(offset).copied());
            if count == 3 && ids == [Some(b'R'), Some(b'G'), Some(b'B')] {
                return Err(malformed(marker_end + 8, "RGB JPEG components are not modelled"));
            }
            let (pixel_format, color_range) = modeled_format(bits_per_sample, &sampling)?;
            return Ok(MjpegSof {
                bits_per_sample,
                width,
                height,
                component_count,
                sampling,
                pixel_format,
                color_range,
                profile: match marker {
                    0xc0 => "Baseline",
                    0xc1 => "Sequential",
                    _ => "Progressive",
                },
                jfif_aspect,
            });
        }

        if matches!(marker, 0xd8 | 0xd9 | 0x01 | 0xd0..=0xd7) {
            continue;
        }
        let segment_size = usize::from(be_u16(bytes, marker_end, "truncated JPEG marker segment length")?);
        if segment_size < 2 {
            return Err(malformed(marker_end, "invalid JPEG marker segment length"));
        }
        let segment_start = marker_end
            .checked_add(2)
            .ok_or_else(|| malformed(marker_end, "JPEG marker offset overflow"))?;
        let segment_end = marker_end
            .checked_add(segment_size)
            .ok_or_else(|| malformed(marker_end, "JPEG marker size overflow"))?;
        let payload = bytes
            .get(segment_start..segment_end)
            .ok_or_else(|| malformed(bytes.len(), "truncated JPEG marker segment"))?;
        // `JFIF`, a zero byte, the version (2), the unit and the two densities; the decoder takes the densities whatever the
        // unit says, and treats a zero in either as no ratio.
        if marker == 0xe0 && payload.starts_with(b"JFIF") && payload.len() >= 12 {
            let density = |at: usize| payload.get(at..at + 2).and_then(|b| <[u8; 2]>::try_from(b).ok());
            jfif_aspect = density(8)
                .zip(density(10))
                .map(|(x, y)| (u16::from_be_bytes(x), u16::from_be_bytes(y)))
                .filter(|&(x, y)| x != 0 && y != 0);
        }
        if marker == 0xfe && payload.starts_with(b"CS=ITU601") {
            return Err(malformed(segment_start, "JPEG CS=ITU601 comment is not modelled"));
        }
        if marker == 0xee && payload.starts_with(b"Adobe") {
            return Err(malformed(segment_start, "JPEG Adobe transform is not modelled"));
        }
        cursor = segment_end;
    }
    Err(malformed(cursor, "JPEG frame has no supported SOF marker"))
}

#[cfg(test)]
mod tests {
    use super::{ColorRange, parse};
    use proptest::prelude::*;

    const J420: &[u8] = include_bytes!("../tests/fixtures/mjpeg/yuvj420p.jpg");
    const J422: &[u8] = include_bytes!("../tests/fixtures/mjpeg/yuvj422p.jpg");
    const J444: &[u8] = include_bytes!("../tests/fixtures/mjpeg/yuvj444p.jpg");
    const AVI: &[u8] = include_bytes!("../tests/fixtures/riff/avi_mjpeg_pcm.avi");

    /// A JFIF APP0 with the given densities, then a baseline 4:2:0 frame header.
    fn jfif_frame(x: u16, y: u16, marker: u8) -> Vec<u8> {
        let mut bytes = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x02\x00".to_vec();
        bytes.extend(x.to_be_bytes());
        bytes.extend(y.to_be_bytes());
        bytes.extend(b"\x00\x00\xff");
        bytes.push(marker);
        bytes.extend(b"\x00\x11\x08\x00\x18\x00\x20\x03\x01\x22\x00\x02\x11\x00\x03\x11\x00");
        bytes
    }

    #[test]
    fn jfif_densities_are_the_aspect_ratio_and_zero_means_none() {
        assert_eq!(parse(&jfif_frame(3, 4, 0xc0)).map(|s| s.jfif_aspect), Ok(Some((3, 4))));
        assert_eq!(parse(&jfif_frame(0, 4, 0xc0)).map(|s| s.jfif_aspect), Ok(None));
        assert_eq!(parse(J420).map(|s| s.jfif_aspect), Ok(Some((1, 1))));
    }

    #[test]
    fn the_sof_marker_names_the_profile() {
        for (marker, profile) in [(0xc0, "Baseline"), (0xc1, "Sequential"), (0xc2, "Progressive")] {
            assert_eq!(parse(&jfif_frame(1, 1, marker)).map(|s| s.profile), Ok(profile));
        }
    }

    #[test]
    fn reference_frames_match_ffprobe_fields() {
        for (bytes, format) in [(J420, "yuvj420p"), (J422, "yuvj422p"), (J444, "yuvj444p")] {
            let result = parse(bytes);
            assert!(result.is_ok(), "{format}: {result:?}");
            if let Ok(sof) = result {
                assert_eq!(
                    (sof.bits_per_sample, sof.width, sof.height, sof.component_count),
                    (8, 32, 24, 3)
                );
                assert_eq!((sof.pixel_format, sof.color_range), (format, ColorRange::Full));
            }
        }
    }

    #[test]
    fn hand_built_gray_and_itu601_comment_are_respected() {
        let gray = b"\xff\xd8\xff\xc0\x00\x0b\x08\x00\x18\x00\x20\x01\x01\x11\x00";
        assert_eq!(parse(gray).map(|sof| sof.pixel_format), Ok("gray"));
        let itu601 = b"\xff\xd8\xff\xfe\x00\x0bCS=ITU601\xff\xc0\x00\x11\x08\x00\x18\x00\x20\x03\x01\x22\x00\x02\x11\x00\x03\x11\x00";
        assert!(parse(itu601).is_err());
        let rgb = b"\xff\xd8\xff\xc0\x00\x11\x08\x00\x18\x00\x20\x03R\x11\x00G\x11\x00B\x11\x00";
        assert!(parse(rgb).is_err());
        let lossless = b"\xff\xd8\xff\xc3\x00\x11\x08\x00\x18\x00\x20\x03\x01\x11\x00\x02\x11\x00\x03\x11\x00";
        assert!(parse(lossless).is_err());
        let twelve_bit = b"\xff\xd8\xff\xc1\x00\x0b\x0c\x00\x18\x00\x20\x01\x01\x11\x00";
        assert!(parse(twelve_bit).is_err());
    }

    #[test]
    fn avi_mjpeg_frame_matches_ffprobe() -> Result<(), &'static str> {
        let start = AVI
            .windows(2)
            .position(|pair| pair == b"\xff\xd8")
            .ok_or("AVI contains an MJPEG frame")?;
        let after_start = AVI.get(start..).ok_or("AVI frame start is in bounds")?;
        let end = after_start
            .windows(2)
            .position(|pair| pair == b"\xff\xd9")
            .and_then(|offset| offset.checked_add(2))
            .ok_or("AVI frame has an EOI marker")?;
        let frame = after_start.get(..end).ok_or("AVI frame end is in bounds")?;
        let sof = parse(frame).map_err(|error| error.reason)?;
        assert_eq!(
            (sof.width, sof.height, sof.pixel_format, sof.color_range),
            (160, 120, "yuvj444p", ColorRange::Full)
        );
        Ok(())
    }

    #[test]
    fn truncated_and_mutated_frames_are_rejected() {
        let truncated_sof = J420.get(..250);
        assert!(truncated_sof.is_some_and(|prefix| parse(prefix).is_err()));
        let mut changed = J420.to_vec();
        if let Some(byte) = changed.get_mut(0) {
            *byte = 0;
        }
        assert!(parse(&changed).is_err());
    }

    proptest! {
        #[test]
        fn arbitrary_jpeg_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse(&bytes);
        }
    }
}
