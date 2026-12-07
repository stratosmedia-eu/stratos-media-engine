// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Robert Marston
// Copyright (c) Stratos Contributors. Modified: ported the Maxis XA probe and header to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/xa.c @ 1041abdc962f

//! The Maxis XA header: what `xa_probe` and `xa_read_header` (`libavformat/xa.c`) make of an `.xa` file. **Not
//! wired** into `sme probe` yet.
//!
//! The header is 24 little-endian bytes: a four-byte tag (`XA` then `\0`, `I` or `J`, and `\0`), the output size (32-bit,
//! not used here), a two-byte tag field (skipped), the channel count (16-bit), the sample rate (32-bit), the average byte
//! rate and the block align (skipped), and the bits per sample (16-bit, skipped by the reader but used by the probe).
//!
//! The reader's bit rate is `15 * channels * 8 * sample_rate / 28`, clipped to `0..=i32::MAX`, as the reference computes it.
//! The reference holds the sample rate in a C `int`; a rate above `i32::MAX` is refused here (see the report).

use crate::malformed::{Error, Malformed, Result};

/// The tag of the first form of an XA file (`XA00_TAG`): `X`, `A`, 0, 0 in file order.
const TAG_XA00: [u8; 4] = [b'X', b'A', 0, 0];
/// The tag of the second form (`XAI0_TAG`).
const TAG_XAI0: [u8; 4] = [b'X', b'A', b'I', 0];
/// The tag of the third form (`XAJ0_TAG`).
const TAG_XAJ0: [u8; 4] = [b'X', b'A', b'J', 0];
/// Bytes the probe needs (`buf_size < 24`, `xa_probe`).
const HEADER_LEN: usize = 24;
/// Probe score of a file whose header passes the checks: `AVPROBE_SCORE_EXTENSION`.
pub const PROBE_EXTENSION: u8 = 50;
/// The largest channel count the probe accepts (`channels > 8`, `xa_probe`).
const PROBE_MAX_CHANNELS: u16 = 8;
/// The reader clips the bit rate to the C `int` range (`av_clip(..., 0, INT_MAX)`).
const BIT_RATE_CLIP: u64 = i32::MAX as u64;
/// The largest sample rate the probe accepts (`srate > 192000`, `xa_probe`).
const PROBE_MAX_RATE: u32 = 192_000;

/// The XA header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XaHeader {
    /// Channel count (1 or more).
    pub channels: u32,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// The bit rate the demuxer sets: `15 * channels * 8 * sample_rate / 28`, clipped to `0..=i32::MAX`.
    pub bit_rate: u32,
    /// The bits per sample from the header (the probe checks it: 4 to 32).
    pub bits_per_sample: u16,
}

/// The probe score of a file, as `xa_probe` gives it: [`PROBE_EXTENSION`] when the tag is one of the three XA tags and the
/// channel count, the sample rate and the bits per sample are in the range the probe accepts, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < HEADER_LEN {
        return 0;
    }
    let tag = data.get(..4);
    if tag != Some(&TAG_XA00[..]) && tag != Some(&TAG_XAI0[..]) && tag != Some(&TAG_XAJ0[..]) {
        return 0;
    }
    let (Some(channels), Some(rate), Some(bits)) = (le16(data, 10), le32(data, 12), le16(data, 22)) else {
        return 0;
    };
    if channels == 0 || channels > PROBE_MAX_CHANNELS || rate == 0 || rate > PROBE_MAX_RATE || !(4..=32).contains(&bits)
    {
        return 0;
    }
    PROBE_EXTENSION
}

/// Parses the XA header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than the header, the tag is not one of the three XA tags, the channel count
/// or the sample rate is zero, or the sample rate is above `i32::MAX` (negative in the reference's `int`).
pub fn parse(data: &[u8]) -> Result<XaHeader> {
    let tag = data.get(..4);
    if tag != Some(&TAG_XA00[..]) && tag != Some(&TAG_XAI0[..]) && tag != Some(&TAG_XAJ0[..]) {
        return Err(Malformed::new(0, "not a Maxis XA file").into());
    }
    let short = || Error::from(Malformed::new(at(data.len()), "truncated XA header"));
    let channels = le16(data, 10).ok_or_else(short)?;
    let sample_rate = le32(data, 12).ok_or_else(short)?;
    let bits_per_sample = le16(data, 22).ok_or_else(short)?;
    if channels == 0 {
        return Err(Malformed::new(10, "XA with no channels").into());
    }
    if sample_rate == 0 {
        return Err(Malformed::new(12, "XA with no sample rate").into());
    }
    if i32::try_from(sample_rate).is_err() {
        return Err(Malformed::new(12, "XA sample rate above the C int range").into());
    }
    // `av_clip(15LL * channels * 8 * sample_rate / 28, 0, INT_MAX)`, in 64-bit arithmetic.
    let bit_rate = u64::from(channels)
        .checked_mul(15 * 8)
        .and_then(|v| v.checked_mul(u64::from(sample_rate)))
        .map_or(u64::from(u32::MAX), |v| v / 28)
        .min(BIT_RATE_CLIP);
    Ok(XaHeader {
        channels: u32::from(channels),
        sample_rate,
        bit_rate: u32::try_from(bit_rate).unwrap_or(0),
        bits_per_sample,
    })
}

fn le16(data: &[u8], at_offset: usize) -> Option<u16> {
    data.get(at_offset..)
        .and_then(|rest| rest.first_chunk::<2>())
        .map(|bytes| u16::from_le_bytes(*bytes))
}

fn le32(data: &[u8], at_offset: usize) -> Option<u32> {
    data.get(at_offset..)
        .and_then(|rest| rest.first_chunk::<4>())
        .map(|bytes| u32::from_le_bytes(*bytes))
}

fn at(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 24-byte XA header with the given tag, channels, rate and bits per sample.
    fn header(tag: [u8; 4], channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out
    }

    #[test]
    fn mono_22050_bit_rate_is_the_reference_formula() {
        let parsed = parse(&header(TAG_XA00, 1, 22050, 16)).unwrap();
        assert_eq!((parsed.channels, parsed.sample_rate), (1, 22050));
        assert_eq!(parsed.bit_rate, 94_500);
    }

    #[test]
    fn stereo_8000_bit_rate_truncates_like_the_reference() {
        assert_eq!(parse(&header(TAG_XAJ0, 2, 8000, 16)).unwrap().bit_rate, 68_571);
    }

    #[test]
    fn all_three_tags_are_accepted() {
        for tag in [TAG_XA00, TAG_XAI0, TAG_XAJ0] {
            assert_eq!(probe_score(&header(tag, 2, 44100, 16)), PROBE_EXTENSION);
            assert!(parse(&header(tag, 2, 44100, 16)).is_ok());
        }
    }

    #[test]
    fn a_wrong_tag_is_not_xa() {
        assert_eq!(probe_score(&header(*b"RIFF", 1, 22050, 16)), 0);
        assert!(matches!(
            parse(&header(*b"RIFF", 1, 22050, 16)),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn the_probe_refuses_what_the_reader_would_only_check_later() {
        assert_eq!(probe_score(&header(TAG_XA00, 9, 22050, 16)), 0);
        assert_eq!(probe_score(&header(TAG_XA00, 1, 200_000, 16)), 0);
        assert_eq!(probe_score(&header(TAG_XA00, 1, 22050, 3)), 0);
        assert_eq!(probe_score(&header(TAG_XA00, 1, 22050, 33)), 0);
        assert_eq!(probe_score(&header(TAG_XA00, 1, 22050, 16)[..23]), 0);
    }

    #[test]
    fn zero_channels_zero_rate_and_a_rate_above_int_are_malformed() {
        assert!(matches!(
            parse(&header(TAG_XA00, 0, 22050, 16)),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(parse(&header(TAG_XA00, 1, 0, 16)), Err(Error::Malformed(_))));
        assert!(matches!(
            parse(&header(TAG_XA00, 1, 0x8000_0000, 16)),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn every_prefix_shorter_than_the_header_is_an_error_not_a_panic() {
        let bytes = header(TAG_XAI0, 2, 44100, 16);
        for len in 0..HEADER_LEN {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }

        #[test]
        fn an_accepted_header_has_a_bit_rate_within_int(channels in 1u16..=8, rate in 1u32..=192_000) {
            let parsed = parse(&header(TAG_XA00, channels, rate, 16)).unwrap();
            assert!(u64::from(parsed.bit_rate) <= BIT_RATE_CLIP);
            assert_eq!(parsed.sample_rate, rate);
        }
    }
}
