// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Daniel Verkamp <daniel@drv.nu>
// Copyright (c) 2008 robs@users.sourceforge.net
// Copyright (c) Stratos Contributors. Modified: ported the SoX native probe and header to Rust, 2026-10-31.
// Derived from: ffmpeg/libavformat/soxdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/sox.h @ 1041abdc962f

//! The SoX native header: what `sox_probe` and `sox_read_header` (`libavformat/soxdec.c`) make of a `.sox` file.
//! **Not wired** into `sme probe` yet.
//!
//! The file starts with the magic `.SoX` (little-endian file) or `XoS.` (big-endian file). Then come the header size
//! (`header_size`, 32-bit), an 8-byte sample count (ignored), the sample rate as a 64-bit IEEE double, the channel count and
//! the comment size, all in the file's byte order. The comment (`comment_size` bytes) follows, and the audio starts at
//! `header_size + 4`. The header size counts everything after the magic, and `header_size + 4` is a multiple of 8.
//!
//! The reference holds the channel count in a C `int` and the comment size in an unsigned 32-bit value; the sample rate is
//! truncated to an integer after the checks. The metadata comment is a C string, so the text ends at its first NUL.

use crate::malformed::{Error, Malformed, Result};

/// `SOX_TAG` (`sox.h`) as the bytes of a little-endian file: `.SoX`.
const MAGIC_LE: [u8; 4] = *b".SoX";
/// The same tag as the bytes of a big-endian file: `XoS.`.
const MAGIC_BE: [u8; 4] = *b"XoS.";
/// `SOX_FIXED_HDR` (`sox.h`): the fixed part of the header after the magic, in bytes.
const FIXED_HEADER: u32 = 4 + 8 + 8 + 4 + 4;
/// The channel count the reference accepts: 1 to 65535 (`soxdec.c`, "reserve top 16 bits").
const MAX_CHANNELS: i32 = 65_535;
/// Bits per sample of the stream: the reference reports every SoX file as 32-bit (`bits_per_coded_sample = 32`).
const BITS_PER_SAMPLE: u64 = 32;
/// Probe score of a file with a magic and non-zero header fields: `AVPROBE_SCORE_MAX`.
pub const PROBE_MAX: u8 = 100;

/// The SoX header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct SoxHeader<'a> {
    /// The FFmpeg codec name: `pcm_s32le` for a little-endian file, `pcm_s32be` for a big-endian one.
    pub codec_name: &'static str,
    /// Sample rate in hertz (the double, truncated).
    pub sample_rate: u32,
    /// Channel count (1 to 65535).
    pub channels: u32,
    /// The bit rate the demuxer sets: `sample_rate * 32 * channels`.
    pub bit_rate: u64,
    /// The block align the demuxer sets: `32 * channels / 8`.
    pub block_align: u32,
    /// Offset of the first audio sample: `header_size + 4`.
    pub data_offset: u64,
    /// The metadata comment: the comment bytes up to the first NUL, as the reference's C string; empty when there is none.
    pub comment: &'a [u8],
}

/// The probe score of a file, as `sox_probe` gives it: [`PROBE_MAX`] when the first four bytes are the magic in either byte
/// order and the header size and the channel count (bytes 4 and 24) are not zero, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let magic = data.get(..4);
    if magic != Some(&MAGIC_LE[..]) && magic != Some(&MAGIC_BE[..]) {
        return 0;
    }
    let nonzero = |at: usize| data.get(at..at + 4).is_some_and(|bytes| bytes != &[0u8; 4][..]);
    if nonzero(4) && nonzero(24) { PROBE_MAX } else { 0 }
}

/// Parses the SoX header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the magic is missing, the file ends inside the fixed header or the comment, the comment size is
/// too large for the reference's unsigned arithmetic, the sample rate is not a number, not positive, above the C `int`
/// range or below 1 Hz, the channel count is not 1 to 65535, or the header size is not `header_size + 4` a multiple of 8 or
/// is smaller than the fixed header and the comment.
pub fn parse(data: &[u8]) -> Result<SoxHeader<'_>> {
    let &[m0, m1, m2, m3, ..] = data else {
        return Err(Malformed::new(0, "truncated SoX header").into());
    };
    let little = match [m0, m1, m2, m3] {
        MAGIC_LE => true,
        MAGIC_BE => false,
        _ => return Err(Malformed::new(0, "not a SoX file").into()),
    };
    let u32_at = |at: usize| -> Result<u32> {
        let bytes = data
            .get(at..)
            .and_then(|rest| rest.first_chunk::<4>())
            .ok_or_else(|| Error::from(Malformed::new(at as u64, "truncated SoX header")))?;
        Ok(if little {
            u32::from_le_bytes(*bytes)
        } else {
            u32::from_be_bytes(*bytes)
        })
    };
    let header_size = u32_at(4)?;
    let rate_bytes = data
        .get(16..24)
        .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
        .ok_or_else(|| Error::from(Malformed::new(16, "truncated SoX header")))?;
    let rate = if little {
        f64::from_le_bytes(rate_bytes)
    } else {
        f64::from_be_bytes(rate_bytes)
    };
    let channels = u32_at(24)?;
    let comment_size = u32_at(28)?;

    if comment_size > u32::MAX - FIXED_HEADER - 4 {
        return Err(Malformed::new(28, "invalid SoX comment size").into());
    }
    if rate.is_nan() || rate <= 0.0 || rate > f64::from(i32::MAX) {
        return Err(Malformed::new(16, "invalid SoX sample rate").into());
    }
    let sample_rate = rate.trunc();
    if sample_rate < 1.0 {
        return Err(Malformed::new(16, "SoX sample rate below 1 Hz").into());
    }
    // The reference's channel count is a C `int`: a value above `i32::MAX` is negative there, so it is refused too.
    let channels_signed = i32::try_from(channels).unwrap_or(-1);
    if !(1..=MAX_CHANNELS).contains(&channels_signed) {
        return Err(Malformed::new(24, "invalid SoX channel count").into());
    }
    // `(header_size + 4) & 7` and `header_size < SOX_FIXED_HDR + comment_size` in the reference's unsigned arithmetic.
    if header_size.wrapping_add(4) & 7 != 0 || header_size < FIXED_HEADER + comment_size {
        return Err(Malformed::new(4, "invalid SoX header").into());
    }

    let comment_len = usize::try_from(comment_size).map_err(|_| Malformed::new(28, "SoX comment size"))?;
    let comment = match comment_len {
        0 => &[],
        len => data
            .get(32..32 + len)
            .ok_or_else(|| Malformed::new(32, "truncated SoX comment"))?,
    };
    let comment = comment.split(|&b| b == 0).next().unwrap_or_default();

    let sample_rate = sample_rate as u32;
    let bit_rate = u64::from(sample_rate)
        .checked_mul(BITS_PER_SAMPLE)
        .and_then(|v| v.checked_mul(u64::from(channels)))
        .ok_or_else(|| Malformed::new(16, "SoX bit rate does not fit"))?;
    Ok(SoxHeader {
        codec_name: if little { "pcm_s32le" } else { "pcm_s32be" },
        sample_rate,
        channels,
        bit_rate,
        block_align: 4 * channels,
        data_offset: u64::from(header_size) + 4,
        comment,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian header with `comment` bytes after the fixed part; `header_size` is computed so that it is valid.
    fn file(rate: f64, channels: u32, comment: &[u8]) -> Vec<u8> {
        let header_size = FIXED_HEADER + u32::try_from(comment.len()).unwrap();
        let mut out = b".SoX".to_vec();
        out.extend_from_slice(&header_size.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&u32::try_from(comment.len()).unwrap().to_le_bytes());
        out.extend_from_slice(comment);
        while out.len() < usize::try_from(header_size).unwrap() + 4 {
            out.push(0);
        }
        out
    }

    #[test]
    fn mono_8000_without_comment_starts_at_offset_32() {
        let bytes = file(8000.0, 1, b"");
        let header = parse(&bytes).unwrap();
        assert_eq!(
            (header.codec_name, header.sample_rate, header.channels),
            ("pcm_s32le", 8000, 1)
        );
        assert_eq!(
            (header.bit_rate, header.block_align, header.data_offset),
            (256_000, 4, 32)
        );
        assert!(header.comment.is_empty());
    }

    #[test]
    fn a_comment_moves_the_audio_and_stops_at_its_nul() {
        let bytes = file(22050.0, 2, b"hello\0ju");
        let header = parse(&bytes).unwrap();
        assert_eq!(header.comment, b"hello");
        assert_eq!(header.data_offset, 40);
        assert_eq!(header.bit_rate, 1_411_200);
    }

    #[test]
    fn a_big_endian_file_is_pcm_s32be() {
        let mut bytes = file(8000.0, 1, b"");
        bytes[..4].copy_from_slice(b"XoS.");
        bytes[4..8].reverse();
        bytes[16..24].reverse();
        bytes[24..28].reverse();
        bytes[28..32].reverse();
        let header = parse(&bytes).unwrap();
        assert_eq!(header.codec_name, "pcm_s32be");
        assert_eq!((header.sample_rate, header.channels), (8000, 1));
    }

    #[test]
    fn the_rate_is_truncated_and_a_fraction_is_accepted() {
        assert_eq!(parse(&file(8000.75, 1, b"")).unwrap().sample_rate, 8000);
    }

    #[test]
    fn probe_scores_the_magic_with_nonzero_fields() {
        assert_eq!(probe_score(&file(8000.0, 1, b"")), PROBE_MAX);
        let mut zero_channels = file(8000.0, 1, b"");
        zero_channels[24..28].fill(0);
        assert_eq!(probe_score(&zero_channels), 0);
        assert_eq!(probe_score(b"RIFF"), 0);
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn a_bad_rate_or_channel_count_is_malformed() {
        assert!(matches!(parse(&file(0.0, 1, b"")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(-8000.0, 1, b"")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(f64::NAN, 1, b"")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(3.0e9, 1, b"")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(0.5, 1, b"")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(8000.0, 0, b"")), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(8000.0, 65_536, b"")), Err(Error::Malformed(_))));
        assert!(matches!(
            parse(&file(8000.0, 0x8000_0001, b"")),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn a_header_size_that_is_not_aligned_or_too_small_is_malformed() {
        let mut misaligned = file(8000.0, 1, b"");
        misaligned[4..8].copy_from_slice(&29u32.to_le_bytes());
        assert!(matches!(parse(&misaligned), Err(Error::Malformed(_))));
        let mut small = file(8000.0, 1, b"hi");
        small[4..8].copy_from_slice(&28u32.to_le_bytes());
        assert!(matches!(parse(&small), Err(Error::Malformed(_))));
    }

    #[test]
    fn a_comment_size_too_large_for_unsigned_arithmetic_is_malformed() {
        let mut bytes = file(8000.0, 1, b"");
        bytes[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(parse(&bytes), Err(Error::Malformed(_))));
    }

    #[test]
    fn every_prefix_shorter_than_the_header_is_an_error_not_a_panic() {
        let bytes = file(8000.0, 1, b"hello\0ju");
        for len in 0..bytes.len() {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }

        #[test]
        fn an_accepted_header_has_a_valid_rate_and_channels(rate in 1u32..=192_000, channels in 1u32..=8) {
            let bytes = file(f64::from(rate), channels, b"");
            let header = parse(&bytes).unwrap();
            assert_eq!(header.sample_rate, rate);
            assert_eq!(header.channels, channels);
        }
    }
}
