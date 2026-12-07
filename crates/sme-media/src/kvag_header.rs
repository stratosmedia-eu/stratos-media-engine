// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2020 Zane van Iperen (zane@zanevaniperen.com)
// Copyright (c) Stratos Contributors. Modified: ported the KVAG probe and 14-byte header reader to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/kvag.c @ 1041abdc962f

//! The Simon & Schuster Interactive VAG header: what `kvag_probe` and `kvag_read_header` (`libavformat/kvag.c`) make
//! of a file. **Not wired** into `sme probe` yet.
//!
//! A KVAG file starts with `KVAG` and a 14-byte header: a little-endian data size, a sample rate (a positive `int`) and a
//! 16-bit stereo flag. The audio is IMA SSI ADPCM: 4 bits per sample, one channel or two, block align 1. The duration is
//! `data_size * (8 / 4) / channels` in 32-bit unsigned arithmetic, as the reader computes it. Packets are not read here.
//!
//! Differences to the reader: `parse` takes the 14 bytes and does not check the magic (the reader does not check it either,
//! only the probe does); a file shorter than 14 bytes is malformed.

use crate::malformed::{Malformed, Result};

/// Probe score: `AVPROBE_SCORE_EXTENSION + 1`.
pub const PROBE_SCORE: u8 = 51;
/// The magic, `KVAG` read as a little-endian word.
pub const MAGIC: &[u8; 4] = b"KVAG";
/// Bytes in the header (`KVAG_HEADER_SIZE`).
pub const HEADER_SIZE: usize = 14;
/// Bits per sample of IMA SSI ADPCM.
const BITS_PER_SAMPLE: u32 = 4;
/// Block align the reader sets.
const BLOCK_ALIGN: u32 = 1;

/// What the reader makes of a KVAG header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KvagHeader {
    /// The data size as stored.
    pub data_size: u32,
    /// Sample rate in Hz, positive.
    pub sample_rate: u32,
    /// 1 for mono, 2 when the stereo flag is set.
    pub channels: u32,
    /// Bits per coded sample: always 4 (IMA SSI ADPCM).
    pub bits_per_coded_sample: u32,
    /// Block align: always 1.
    pub block_align: u32,
    /// Bit rate: `channels * sample_rate * 4`.
    pub bit_rate: u64,
    /// Duration in samples: `data_size * 2 / channels` in 32-bit unsigned arithmetic (the reader's wrap is kept).
    pub duration_samples: u32,
}

/// The probe score: [`PROBE_SCORE`] when the buffer starts with `KVAG`, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) == Some(&MAGIC[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the 14-byte KVAG header.
///
/// # Errors
///
/// [`Malformed`] when `data` is shorter than 14 bytes or the sample rate is not positive (the reader's `int` test).
pub fn parse(data: &[u8]) -> Result<KvagHeader> {
    let header = data
        .get(..HEADER_SIZE)
        .ok_or_else(|| Malformed::new(data.len() as u64, "KVAG header cut by the end of the file"))?;
    let word = |at: usize| -> std::result::Result<[u8; 4], Malformed> {
        header
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| Malformed::new(at as u64, "KVAG header cut by the end of the file"))
    };
    let data_size = u32::from_le_bytes(word(4)?);
    // The reader keeps the rate as a C `int`, so a value above `i32::MAX` is negative and refused too.
    let sample_rate = u32::from_le_bytes(word(8)?);
    if sample_rate == 0 || sample_rate > i32::MAX as u32 {
        return Err(Malformed::new(8, "KVAG sample rate is not positive").into());
    }
    let stereo = header
        .get(12..14)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u16::from_le_bytes);
    let channels = if stereo != 0 { 2 } else { 1 };
    let bit_rate = u64::from(channels) * u64::from(sample_rate) * u64::from(BITS_PER_SAMPLE);
    let duration_samples = data_size.wrapping_mul(8 / BITS_PER_SAMPLE) / channels;
    Ok(KvagHeader {
        data_size,
        sample_rate,
        channels,
        bits_per_coded_sample: BITS_PER_SAMPLE,
        block_align: BLOCK_ALIGN,
        bit_rate,
        duration_samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A KVAG header with the given fields.
    fn header(data_size: u32, sample_rate: i32, stereo: u16) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&data_size.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&stereo.to_le_bytes());
        out
    }

    #[test]
    fn mono_header_matches_the_reference() {
        // ffprobe on a reference-written file: adpcm_ima_ssi, sample_rate=22050, channels=1, duration_ts=11026, bit_rate=88200
        let parsed = parse(&header(5513, 22050, 0)).unwrap();
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.duration_samples, 11026);
        assert_eq!(parsed.bit_rate, 88_200);
        assert_eq!(parsed.block_align, 1);
    }

    #[test]
    fn stereo_header_matches_the_reference() {
        // ffprobe: sample_rate=32000 channels=2 duration_ts=8000 bit_rate=256000 (data 8000 bytes)
        let parsed = parse(&header(8000, 32000, 1)).unwrap();
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.duration_samples, 8000);
        assert_eq!(parsed.bit_rate, 256_000);
    }

    #[test]
    fn data_size_doubling_wraps_as_the_reader_does() {
        let parsed = parse(&header(0x8000_0000, 8000, 0)).unwrap();
        assert_eq!(parsed.duration_samples, 0);
    }

    #[test]
    fn probe_needs_the_magic() {
        assert_eq!(probe_score(&header(1, 8000, 0)), PROBE_SCORE);
        assert_eq!(probe_score(b"RIFF"), 0);
    }

    #[test]
    fn short_or_non_positive_headers_are_malformed() {
        assert!(parse(&header(1, 8000, 0)[..13]).is_err());
        assert!(parse(&header(1, 0, 0)).is_err());
        assert!(parse(&header(1, -8000, 0)).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
