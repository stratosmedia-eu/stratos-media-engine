// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Sony PS2 ADS header reader to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/ads.c @ 1041abdc962f

//! The Sony PS2 ADS header: what `ads_probe` and `ads_read_header` (`libavformat/ads.c`) make of a file whose first
//! block starts with `SShd` and has `SSbd` at 32. **Not wired** into `sme probe` yet.
//!
//! The fields are little-endian: the codec (1 is 16-bit planar PCM, anything else is PlayStation ADPCM) at 8, the sample rate
//! at 12, the channel count at 16, the align per channel at 20 and the size at 36. The block align is the channel count times the
//! align. For PlayStation ADPCM the duration is taken from the size when it is at least 0x40 bytes:
//! `(size - 0x40) / 16 / channels * 28` samples.
//!
//! **Differences** from the reader: a header shorter than 40 bytes is refused (the reader's size field lies past it).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The size of the header prefix the reader needs.
pub const HEADER_BYTES: usize = 40;
/// The size below which a PlayStation ADPCM file gives no duration (`0x40`).
pub const MIN_DURATION_SIZE: u64 = 0x40;
/// Bytes per PlayStation ADPCM frame per channel.
pub const PSX_FRAME_BYTES: u64 = 16;
/// Samples per PlayStation ADPCM frame.
pub const PSX_FRAME_SAMPLES: u64 = 28;

/// The codec the ADS header names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdsCodec {
    /// 16-bit little-endian planar PCM (`pcm_s16le_planar`, codec value 1).
    PcmS16LePlanar,
    /// PlayStation ADPCM (`adpcm_psx`, any other codec value).
    AdpcmPsx,
}

/// The fields the reader makes of an ADS header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdsHeader {
    /// The codec.
    pub codec: AdsCodec,
    /// The sample rate in hertz (positive as a C `int`).
    pub sample_rate: u32,
    /// The channel count (positive as a C `int`).
    pub channels: u32,
    /// The block align: channels times the per-channel align.
    pub block_align: u32,
    /// The duration in samples, for PlayStation ADPCM with a size of at least 0x40 bytes.
    pub duration: Option<u64>,
}

/// The probe score: [`PROBE_SCORE`] for `SShd` at 0 and `SSbd` at 32; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) == Some(b"SShd".as_slice()) && data.get(32..36) == Some(b"SSbd".as_slice()) {
        PROBE_SCORE
    } else {
        0
    }
}

fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Parse the ADS header of a file.
///
/// # Errors
///
/// [`Malformed`] when the file is shorter than [`HEADER_BYTES`], is not `SShd` with `SSbd` at 32, has a sample rate or channel
/// count that is not positive, or has an align that is zero or makes the block align overflow a C `int`.
pub fn parse(data: &[u8]) -> Result<AdsHeader, Malformed> {
    if probe_score(data) == 0 {
        return Err(Malformed::new(0, "not an ADS file"));
    }
    if data.len() < HEADER_BYTES {
        return Err(Malformed::new(
            u64::try_from(data.len()).unwrap_or(u64::MAX),
            "truncated ADS header",
        ));
    }
    let codec_value = le32(data, 8).unwrap_or(0);
    let sample_rate = le32(data, 12).unwrap_or(0);
    let channels = le32(data, 16).unwrap_or(0);
    let align = le32(data, 20).unwrap_or(0);
    let size = u64::from(le32(data, 36).unwrap_or(0));
    if i32::try_from(sample_rate).map_or(true, |rate| rate <= 0) {
        return Err(Malformed::new(12, "ADS sample rate not positive"));
    }
    if i32::try_from(channels).map_or(true, |count| count <= 0) {
        return Err(Malformed::new(16, "ADS channel count not positive"));
    }
    if align == 0 || u64::from(align) > u64::from(i32::MAX.unsigned_abs()) / u64::from(channels) {
        return Err(Malformed::new(20, "ADS align out of range"));
    }
    let codec = if codec_value == 1 {
        AdsCodec::PcmS16LePlanar
    } else {
        AdsCodec::AdpcmPsx
    };
    let duration = (codec == AdsCodec::AdpcmPsx && size >= MIN_DURATION_SIZE)
        .then(|| (size - MIN_DURATION_SIZE) / PSX_FRAME_BYTES / u64::from(channels) * PSX_FRAME_SAMPLES);
    Ok(AdsHeader {
        codec,
        sample_rate,
        channels,
        block_align: channels * align,
        duration,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 40-byte ADS header with the given codec, rate, channels, align and size.
    fn file(codec: u32, rate: u32, channels: u32, align: u32, size: u32) -> Vec<u8> {
        let mut out = vec![0u8; HEADER_BYTES];
        out[0..4].copy_from_slice(b"SShd");
        out[8..12].copy_from_slice(&codec.to_le_bytes());
        out[12..16].copy_from_slice(&rate.to_le_bytes());
        out[16..20].copy_from_slice(&channels.to_le_bytes());
        out[20..24].copy_from_slice(&align.to_le_bytes());
        out[32..36].copy_from_slice(b"SSbd");
        out[36..40].copy_from_slice(&size.to_le_bytes());
        out
    }

    #[test]
    fn psx_stereo_duration_follows_the_size() {
        let header = parse(&file(0, 44_100, 2, 16, 0x40 + 16 * 2 * 100)).expect("header");
        assert_eq!(header.codec, AdsCodec::AdpcmPsx);
        assert_eq!(
            (header.sample_rate, header.channels, header.block_align),
            (44_100, 2, 32)
        );
        // (3264 - 0x40) / 16 / 2 * 28 = 100 * 28 = 2800 samples
        assert_eq!(header.duration, Some(2_800));
    }

    #[test]
    fn pcm_planar_has_no_duration() {
        let header = parse(&file(1, 22_050, 1, 2, 10_000)).expect("header");
        assert_eq!(header.codec, AdsCodec::PcmS16LePlanar);
        assert_eq!(header.block_align, 2);
        assert_eq!(header.duration, None);
    }

    #[test]
    fn a_size_below_0x40_gives_no_duration() {
        assert_eq!(parse(&file(0, 44_100, 1, 16, 0x3F)).expect("header").duration, None);
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(0, 0, 1, 16, 0x100)).is_err(), "zero rate");
        assert!(parse(&file(0, 44_100, 0, 16, 0x100)).is_err(), "zero channels");
        assert!(parse(&file(0, 44_100, 1, 0, 0x100)).is_err(), "zero align");
        assert!(
            parse(&file(0, 44_100, 2, 0x4000_0000, 0x100)).is_err(),
            "align overflows the block align"
        );
        let mut not_ads = file(0, 44_100, 1, 16, 0x100);
        not_ads[32] = b'X';
        assert!(parse(&not_ads).is_err(), "no SSbd at 32");
        assert!(parse(&file(0, 44_100, 1, 16, 0x100)[..39]).is_err(), "cut header");
    }

    #[test]
    fn probe_needs_both_magics() {
        assert_eq!(probe_score(&file(0, 44_100, 1, 16, 0x100)), PROBE_SCORE);
        assert_eq!(probe_score(b"SShd"), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
