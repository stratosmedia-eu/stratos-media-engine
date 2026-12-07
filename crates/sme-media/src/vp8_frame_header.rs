// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. Modified: ported VP8 parser header fields, 2026-10-30.
// Derived from: ffmpeg/libavcodec/vp8_parser.c @ 1041abdc962f

//! VP8 frame-tag and keyframe dimensions selected by FFmpeg's parser.

use crate::malformed::Malformed;

const KEYFRAME_SYNC: u32 = 0x2a019d;
const DIMENSION_MASK: u16 = 0x3fff;

/// Fields populated by FFmpeg's `vp8_parser.c` frame parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vp8FrameHeader {
    /// VP8 frame profile (0 through 3).
    pub profile: u8,
    /// True for an intra-coded keyframe; false for an interframe.
    pub key_frame: bool,
    /// Width from a complete keyframe header; interframes do not carry it here.
    pub width: Option<u16>,
    /// Height from a complete keyframe header; interframes do not carry it here.
    pub height: Option<u16>,
    /// `FFALIGN(width, 16)` as stored by FFmpeg for keyframes.
    pub coded_width: Option<u16>,
    /// `FFALIGN(height, 16)` as stored by FFmpeg for keyframes.
    pub coded_height: Option<u16>,
}

/// Parse the frame tag and keyframe's start code and dimensions.
///
/// FFmpeg accepts a three-byte tag before a keyframe's ten-byte dimensions arrive, so such
/// prefixes return the frame type/profile with dimensions absent. Dimension scale bits are ignored.
pub fn parse(data: &[u8]) -> Result<Vp8FrameHeader, Malformed> {
    let first = data
        .first()
        .copied()
        .ok_or_else(|| Malformed::new(0, "truncated VP8 frame tag"))?;
    if data.len() < 3 {
        return Err(Malformed::new(
            u64::try_from(data.len()).unwrap_or(u64::MAX),
            "truncated VP8 frame tag",
        ));
    }
    let profile = (first >> 1) & 7;
    if profile > 3 {
        return Err(Malformed::new(0, "unsupported VP8 profile"));
    }
    let key_frame = first & 1 == 0;
    if !key_frame || data.len() < 10 {
        return Ok(Vp8FrameHeader {
            profile,
            key_frame,
            width: None,
            height: None,
            coded_width: None,
            coded_height: None,
        });
    }
    let sync = read_u24(data, 3).ok_or_else(|| Malformed::new(3, "truncated VP8 keyframe sync code"))?;
    if sync != KEYFRAME_SYNC {
        return Err(Malformed::new(3, "invalid VP8 keyframe sync code"));
    }
    let width = read_u16(data, 6).ok_or_else(|| Malformed::new(6, "truncated VP8 width"))? & DIMENSION_MASK;
    let height = read_u16(data, 8).ok_or_else(|| Malformed::new(8, "truncated VP8 height"))? & DIMENSION_MASK;
    Ok(Vp8FrameHeader {
        profile,
        key_frame,
        width: Some(width),
        height: Some(height),
        coded_width: Some(ffalign16(width)?),
        coded_height: Some(ffalign16(height)?),
    })
}

fn ffalign16(value: u16) -> Result<u16, Malformed> {
    value
        .checked_add(15)
        .map(|aligned| aligned & !15)
        .ok_or_else(|| Malformed::new(6, "VP8 coded dimension overflow"))
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    Some(u16::from_le_bytes(data.get(offset..end)?.try_into().ok()?))
}

fn read_u24(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(3)?;
    let source = data.get(offset..end)?;
    let mut bytes = [0; 4];
    bytes.get_mut(..3)?.copy_from_slice(source);
    Some(u32::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFERENCE_KEYFRAME: &[u8] = include_bytes!("../tests/fixtures/vp8/keyframe.vp8");

    fn keyframe(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0, 0, 0, 0x9d, 0x01, 0x2a];
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes
    }

    #[test]
    fn reference_keyframe_matches_ffprobe_dimensions_and_key_flag() {
        let parsed = parse(REFERENCE_KEYFRAME).expect("reference VP8 keyframe");
        assert_eq!((parsed.profile, parsed.key_frame), (0, true));
        assert_eq!((parsed.width, parsed.height), (Some(64), Some(48)));
        assert_eq!((parsed.coded_width, parsed.coded_height), (Some(64), Some(48)));
    }

    #[test]
    fn keyframe_masks_scale_bits_and_aligns_coded_dimensions() {
        let bytes = keyframe(0x8000 | 641, 0x4000 | 359);
        let parsed = parse(&bytes).expect("scaled VP8 keyframe header");
        assert_eq!((parsed.width, parsed.height), (Some(641), Some(359)));
        assert_eq!((parsed.coded_width, parsed.coded_height), (Some(656), Some(368)));
    }

    #[test]
    fn interframe_and_short_keyframe_preserve_only_available_fields() {
        let inter = parse(&[0x07, 0, 0]).expect("VP8 profile 3 interframe");
        assert_eq!((inter.profile, inter.key_frame, inter.width), (3, false, None));
        let partial_key = parse(&[0, 0, 0]).expect("incomplete keyframe prefix");
        assert_eq!((partial_key.key_frame, partial_key.width), (true, None));
    }

    #[test]
    fn malformed_profiles_and_sync_codes_are_refused() {
        assert!(parse(&[]).is_err());
        assert!(parse(&[0, 0]).is_err());
        assert!(parse(&[0x08, 0, 0]).is_err());
        assert!(parse(&keyframe(640, 360)[..9]).is_ok());
        let mut bad = keyframe(640, 360);
        bad[3] = 0;
        assert!(parse(&bad).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&data);
        }
    }
}
