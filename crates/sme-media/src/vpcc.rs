// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2016 Google Inc.
// Copyright (c) 2016 KongQun Yang (kqyang@google.com)
// Copyright (c) Stratos Contributors. Modified: VP codec configuration parser, 2026-10-25; `get_vp9_level`, 2026-10-26.
// Derived from: ffmpeg/libavformat/vpcc.c @ 1041abdc962f

//! Reads the VP Codec Configuration box (`vpcC`) written for VP9 in ISO BMFF.

use crate::malformed::{Error, Malformed, Result};

/// Maximum `vpcC` record size accepted, including initialization data (64 KiB).
const MAX_VPCC_BYTES: usize = 65_536;
const VPCC_HEADER_SIZE: usize = 12;

/// VP9 fields encoded by the ISO BMFF VP Codec Configuration box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vpcc {
    /// VP9 profile (0–3).
    pub profile: u8,
    /// VP9 level index, as written by FFmpeg.
    pub level: u8,
    /// Coded bit depth (8, 10 or 12).
    pub bit_depth: u8,
    /// VP9 chroma subsampling code (0–3).
    pub chroma_subsampling: u8,
    /// True when the pixel values use the full range.
    pub full_range: bool,
}

/// `get_vp9_level`: the level FFmpeg states for a VP9 stream whose decoder gives none (always, for ffprobe's codec
/// string): from the picture size and the sample rate at `frame_rate` (`num`/`den`; `None` or a zero denominator
/// decides by picture size alone).
pub fn vp9_level(width: u32, height: u32, frame_rate: Option<(u64, u64)>) -> u8 {
    // (maximum luma sample rate, maximum picture size, level) in the order of the source's `if` chain.
    const LEVELS: [(u64, u64, u8); 14] = [
        (829_440, 36_864, 10),
        (2_764_800, 73_728, 11),
        (4_608_000, 122_880, 20),
        (9_216_000, 245_760, 21),
        (20_736_000, 552_960, 30),
        (36_864_000, 983_040, 31),
        (83_558_400, 2_228_224, 40),
        (160_432_128, 2_228_224, 41),
        (311_951_360, 8_912_896, 50),
        (588_251_136, 8_912_896, 51),
        (1_176_502_272, 8_912_896, 52),
        (1_176_502_272, 35_651_584, 60),
        (2_353_004_544, 35_651_584, 61),
        (4_706_009_088, 35_651_584, 62),
    ];
    let picture_size = u64::from(width) * u64::from(height);
    // The source computes the size in an `int`: a size it cannot hold is no level.
    if picture_size == 0 || picture_size > i32::MAX.unsigned_abs().into() {
        return 0;
    }
    let sample_rate = match frame_rate {
        Some((num, den)) if den != 0 => picture_size.saturating_mul(num) / den,
        _ => 0,
    };
    LEVELS
        .iter()
        .find(|&&(rate, size, _)| sample_rate <= rate && picture_size <= size)
        .map_or(0, |&(_, _, level)| level)
}

/// Parses the `vpcC` record payload, excluding the MP4 box header.
pub fn parse_vpcc_record(bytes: &[u8]) -> Result<Vpcc> {
    if bytes.len() > MAX_VPCC_BYTES {
        return Err(malformed(MAX_VPCC_BYTES, "vpcC record exceeds limit"));
    }
    let head = bytes
        .get(..VPCC_HEADER_SIZE)
        .ok_or_else(|| malformed(bytes.len(), "truncated vpcC record"))?;
    let version = *head.first().ok_or_else(|| malformed(0, "missing vpcC version"))?;
    if version != 1 {
        return Err(malformed(0, "unsupported vpcC version"));
    }
    if head.get(1..4) != Some(&[0, 0, 0]) {
        return Err(malformed(1, "nonzero vpcC flags"));
    }
    let profile = *head.get(4).ok_or_else(|| malformed(4, "missing VP9 profile"))?;
    let level = *head.get(5).ok_or_else(|| malformed(5, "missing VP9 level"))?;
    let packed = *head.get(6).ok_or_else(|| malformed(6, "missing VP9 format flags"))?;
    let bit_depth = packed >> 4;
    let chroma_subsampling = (packed >> 1) & 7;
    if profile > 3 || !matches!(bit_depth, 8 | 10 | 12) || chroma_subsampling > 3 {
        return Err(malformed(4, "invalid VP9 profile or pixel format"));
    }
    let data_len = u16::from_be_bytes(
        head.get(10..12)
            .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
            .ok_or_else(|| malformed(10, "missing vpcC initialization size"))?,
    );
    let expected = VPCC_HEADER_SIZE
        .checked_add(usize::from(data_len))
        .ok_or_else(|| malformed(10, "vpcC initialization size overflow"))?;
    if expected != bytes.len() {
        return Err(malformed(10, "vpcC initialization size mismatch"));
    }
    Ok(Vpcc {
        profile,
        level,
        bit_depth,
        chroma_subsampling,
        full_range: packed & 1 != 0,
    })
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod level_tests {
    use super::vp9_level;

    #[test]
    fn levels_follow_picture_size_and_sample_rate() {
        assert_eq!(vp9_level(64, 36, Some((5, 1))), 10);
        assert_eq!(vp9_level(320, 180, Some((25, 1))), 11);
        assert_eq!(vp9_level(1920, 1080, Some((24_000, 1001))), 40);
        assert_eq!(vp9_level(1920, 1080, Some((60, 1))), 41);
        assert_eq!(vp9_level(3840, 2160, Some((30, 1))), 50);
        assert_eq!(vp9_level(1280, 720, None), 31);
        assert_eq!(vp9_level(0, 720, Some((30, 1))), 0);
        assert_eq!(vp9_level(16384, 16384, Some((120, 1))), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/vp9/vp9_profile0_8bit_420.mp4");

    fn fixture_record() -> &'static [u8] {
        let Some(tag) = FIXTURE.windows(4).position(|w| w == b"vpcC") else {
            return &[];
        };
        let Some(size_bytes) = tag.checked_sub(4).and_then(|start| FIXTURE.get(start..tag)) else {
            return &[];
        };
        let Ok(size_bytes) = <[u8; 4]>::try_from(size_bytes) else {
            return &[];
        };
        let box_size = usize::try_from(u32::from_be_bytes(size_bytes)).unwrap_or(0);
        let start = tag.saturating_add(4);
        let end = tag.saturating_sub(4).saturating_add(box_size);
        FIXTURE.get(start..end).unwrap_or(&[])
    }

    #[test]
    fn generated_mp4_vpcc_matches_ffprobe() {
        let config = parse_vpcc_record(fixture_record()).expect("generated vpcC should parse");
        assert_eq!(config.profile, 0); // FFprobe Profile 0
        assert_eq!(config.level, 10); // FFprobe codec_tag_string vp09.00.10.08 (stream.level is -99)
        assert_eq!(config.bit_depth, 8); // FFprobe yuv420p
        assert_eq!(config.chroma_subsampling, 1); // FFprobe yuv420p, 4:2:0 co-located
        assert!(!config.full_range); // FFprobe color_range=tv
    }

    #[test]
    fn truncated_and_mutated_records_are_rejected() {
        let record = fixture_record();
        assert!(parse_vpcc_record(&record[..11]).is_err());
        let mut bad = record.to_vec();
        if let Some(version) = bad.first_mut() {
            *version = 2;
        }
        assert!(parse_vpcc_record(&bad).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_records_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse_vpcc_record(&bytes);
        }
    }
}
