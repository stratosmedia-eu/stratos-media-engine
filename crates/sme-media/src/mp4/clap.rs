// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: ported MOV clean-aperture parsing, 2026-10-29.
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f

//! Parses a MOV `clap` clean-aperture box into frame-cropping offsets.

use crate::malformed::Malformed;

const BOX_BYTES: usize = 40;

/// Crop values applied to the coded frame, in top, bottom, left, right order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crop {
    /// Rows removed from the top.
    pub top: u32,
    /// Rows removed from the bottom.
    pub bottom: u32,
    /// Columns removed from the left.
    pub left: u32,
    /// Columns removed from the right.
    pub right: u32,
}

/// Parse a complete 40-byte `clap` box for a coded frame size.
///
/// Returns `None` when the clean aperture covers the full frame and no cropping side data is needed.
pub fn parse_box(bytes: &[u8], coded_width: u32, coded_height: u32) -> Result<Option<Crop>, Malformed> {
    if bytes.len() != BOX_BYTES {
        return Err(Malformed::new(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "MOV clap box must be 40 bytes",
        ));
    }
    if read_u32(bytes, 0)? != 40 || bytes.get(4..8) != Some(b"clap") {
        return Err(Malformed::new(0, "invalid MOV clap box header"));
    }
    if coded_width == 0 || coded_height == 0 {
        return Err(Malformed::new(0, "MOV clap requires coded frame dimensions"));
    }
    let width_num = read_u32(bytes, 8)?;
    let width_den = read_u32(bytes, 12)?;
    let height_num = read_u32(bytes, 16)?;
    let height_den = read_u32(bytes, 20)?;
    let h_off_num = read_i32(bytes, 24)?;
    let h_off_den = read_i32(bytes, 28)?;
    let v_off_num = read_i32(bytes, 32)?;
    let v_off_den = read_i32(bytes, 36)?;
    if width_den == 0 || height_den == 0 || h_off_den <= 0 || v_off_den <= 0 {
        return Err(Malformed::new(12, "invalid MOV clap rational denominator"));
    }
    if width_num == 0
        || height_num == 0
        || width_num > i32::MAX.unsigned_abs()
        || width_den > i32::MAX.unsigned_abs()
        || height_num > i32::MAX.unsigned_abs()
        || height_den > i32::MAX.unsigned_abs()
    {
        return Err(Malformed::new(8, "invalid MOV clap aperture size"));
    }
    let aperture_width = f64::from(width_num) / f64::from(width_den);
    let aperture_height = f64::from(height_num) / f64::from(height_den);
    let horizontal_offset = f64::from(h_off_num) / f64::from(h_off_den);
    let vertical_offset = f64::from(v_off_num) / f64::from(v_off_den);
    let frame_width = f64::from(coded_width);
    let frame_height = f64::from(coded_height);
    if aperture_width > frame_width || aperture_height > frame_height {
        return Err(Malformed::new(8, "MOV clap aperture exceeds coded frame"));
    }

    // FFmpeg centers the aperture in the frame, applies its rational offset, then converts each
    // boundary to an integer by truncating toward zero before storing frame-cropping side data.
    let center_x = (frame_width - 1.0) / 2.0 + horizontal_offset;
    let center_y = (frame_height - 1.0) / 2.0 + vertical_offset;
    let half_width = (aperture_width - 1.0) / 2.0;
    let half_height = (aperture_height - 1.0) / 2.0;
    // FFmpeg stores each boundary in a `uint64_t` (truncating) before it derives the right and bottom crop in
    // integers, so `right` is `width - 1 - trunc(right boundary)`, not the truncated difference.
    let edge = |value: f64, offset: u64| {
        truncate_to_u32(value).ok_or(Malformed::new(offset, "MOV clap crop boundary exceeds coded frame"))
    };
    let left = edge(center_x - half_width, 24)?;
    let right_boundary = edge(center_x + half_width, 24)?;
    let top = edge(center_y - half_height, 32)?;
    let bottom_boundary = edge(center_y + half_height, 32)?;
    let last_column = coded_width - 1;
    let last_row = coded_height - 1;
    if right_boundary > last_column || bottom_boundary > last_row {
        return Err(Malformed::new(0, "MOV clap crop boundary exceeds coded frame"));
    }
    let right = last_column - right_boundary;
    let bottom = last_row - bottom_boundary;
    if left == 0 && right == 0 && top == 0 && bottom == 0 {
        return Ok(None);
    }
    let too_wide = u64::from(left) + u64::from(right) >= u64::from(coded_width);
    let too_tall = u64::from(top) + u64::from(bottom) >= u64::from(coded_height);
    if too_wide || too_tall {
        return Err(Malformed::new(0, "invalid MOV clap crop size"));
    }
    Ok(Some(Crop {
        top,
        bottom,
        left,
        right,
    }))
}

/// Truncate a nonnegative finite f64 toward zero without a narrowing cast.
fn truncate_to_u32(value: f64) -> Option<u32> {
    if !value.is_finite() || value < 0.0 || value > f64::from(u32::MAX) {
        return None;
    }
    let bits = value.to_bits();
    let biased_exponent = u16::try_from((bits >> 52) & 0x7ff).ok()?;
    if biased_exponent == 0 {
        return Some(0);
    }
    let exponent = i32::from(biased_exponent).checked_sub(1023)?;
    if exponent < 0 {
        return Some(0);
    }
    if exponent > 31 {
        return None;
    }
    let significand = (bits & ((1_u64 << 52) - 1)) | (1_u64 << 52);
    let integer = if exponent >= 52 {
        significand.checked_shl(u32::try_from(exponent - 52).ok()?)?
    } else {
        significand.checked_shr(u32::try_from(52 - exponent).ok()?)?
    };
    u32::try_from(integer).ok()
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, Malformed> {
    let end = offset
        .checked_add(4)
        .ok_or(Malformed::new(0, "MOV clap offset overflow"))?;
    let raw: [u8; 4] = bytes
        .get(offset..end)
        .ok_or(Malformed::new(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated MOV clap box",
        ))?
        .try_into()
        .map_err(|_| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "invalid MOV clap integer"))?;
    Ok(u32::from_be_bytes(raw))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, Malformed> {
    let end = offset
        .checked_add(4)
        .ok_or(Malformed::new(0, "MOV clap offset overflow"))?;
    let raw: [u8; 4] = bytes
        .get(offset..end)
        .ok_or(Malformed::new(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated MOV clap box",
        ))?
        .try_into()
        .map_err(|_| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "invalid MOV clap integer"))?;
    Ok(i32::from_be_bytes(raw))
}

#[cfg(test)]
mod tests {
    use super::{Crop, parse_box};

    fn clap(values: [u32; 8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(40);
        bytes.extend_from_slice(&40_u32.to_be_bytes());
        bytes.extend_from_slice(b"clap");
        for value in values {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes
    }

    fn centered_clap(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(40);
        bytes.extend_from_slice(&40_u32.to_be_bytes());
        bytes.extend_from_slice(b"clap");
        for value in [width, 1, height, 1, 0, 1, 0, 1] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn clap_box_computes_centered_crop_offsets() {
        assert_eq!(
            parse_box(&centered_clap(1_880, 1_040), 1_920, 1_080).expect("valid clap"),
            Some(Crop {
                top: 20,
                bottom: 20,
                left: 20,
                right: 20
            })
        );
    }

    #[test]
    fn full_frame_clap_is_ignored() {
        assert_eq!(parse_box(&centered_clap(1_920, 1_080), 1_920, 1_080), Ok(None));
    }

    #[test]
    fn fractional_crop_edges_truncate_like_ffmpeg() {
        let mut bytes = Vec::with_capacity(40);
        bytes.extend_from_slice(&40_u32.to_be_bytes());
        bytes.extend_from_slice(b"clap");
        for value in [1881_u32, 1, 1041, 1, 1, 2, 1, 2] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        assert_eq!(
            parse_box(&bytes, 1_920, 1_080).expect("valid offset box"),
            Some(Crop {
                top: 20,
                bottom: 19,
                left: 20,
                right: 19
            })
        );
    }

    #[test]
    fn right_crop_is_derived_from_the_truncated_boundary() {
        // width 1920, aperture 1917: boundaries 1.5 and 1917.5 truncate to 1 and 1917; FFmpeg's right is 1919 - 1917.
        assert_eq!(
            parse_box(&centered_clap(1_917, 1_080), 1_920, 1_080),
            Ok(Some(Crop {
                top: 0,
                bottom: 0,
                left: 1,
                right: 2
            }))
        );
    }

    #[test]
    fn clap_rejects_truncation_and_mutated_rationals_or_dimensions() {
        let valid = centered_clap(1_880, 1_040);
        for end in 0..valid.len() {
            assert!(parse_box(valid.get(..end).unwrap_or_default(), 1_920, 1_080).is_err());
        }
        assert!(parse_box(&valid, 0, 1_080).is_err());
        assert!(parse_box(&valid, 1_920, 0).is_err());
        assert!(parse_box(&clap([1_921, 1, 1_080, 1, 0, 1, 0, 1]), 1_920, 1_080).is_err());
        assert!(parse_box(&clap([1_880, 0, 1_080, 1, 0, 1, 0, 1]), 1_920, 1_080).is_err());
        assert!(parse_box(&clap([u32::MAX, 1, 1_080, 1, 0, 1, 0, 1]), 1_920, 1_080).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_clap_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse_box(&bytes, 1_920, 1_080);
        }
    }
}
