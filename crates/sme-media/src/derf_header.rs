// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2020 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Xilam DERF probe and 12-byte header reader to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/derf.c @ 1041abdc962f

//! The Xilam DERF header: what `derf_probe` and `derf_read_header` (`libavformat/derf.c`) make of a file. **Not wired**
//! into `sme probe` yet.
//!
//! A DERF file starts with `DERF`, then little-endian words: the channel count (1 or 2) at 4 and the data size at 8. The
//! audio is `derf_dpcm`, 16-bit samples at 22050 Hz, block align 1; the stream starts right after the 12 bytes. The duration
//! is `data_size / channels` in samples. Packets are read with the raw PCM reader and are not read here.
//!
//! Differences to the reader: the reader reads the words through `avio`, which gives zeros past the end of the file; the same
//! zeros are used here, so a short header fails the channel check.

use crate::malformed::{Malformed, Result};

/// Probe score when the magic and the channel count match: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The magic at offset 0.
pub const MAGIC: &[u8; 4] = b"DERF";
/// Bytes in the header: the magic, the channel count and the data size.
pub const HEADER_SIZE: usize = 12;
/// The sample rate the reader sets.
pub const SAMPLE_RATE: u32 = 22_050;

/// What the reader makes of a DERF header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DerfHeader {
    /// Channels: 1 or 2.
    pub channels: u32,
    /// The data size as stored.
    pub data_size: u32,
    /// Sample rate in Hz: [`SAMPLE_RATE`].
    pub sample_rate: u32,
    /// Block align: always 1.
    pub block_align: u32,
    /// Duration in samples: `data_size / channels` in unsigned arithmetic, as the reader computes it.
    pub duration_samples: u32,
    /// Offset of the first byte of the stream: [`HEADER_SIZE`].
    pub data_offset: usize,
}

/// Reads the little-endian word at `at`. A word past the end reads as zero, as the reader's `avio` reads do.
fn le32(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// The probe score: [`PROBE_SCORE`] when the buffer starts with `DERF` and the word at 4 is 1 or 2, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) != Some(&MAGIC[..]) {
        return 0;
    }
    if matches!(le32(data, 4), 1 | 2) { PROBE_SCORE } else { 0 }
}

/// Parses the DERF header (`derf_read_header`).
///
/// # Errors
///
/// [`Malformed`] when the channel count is neither 1 nor 2.
pub fn parse(data: &[u8]) -> Result<DerfHeader> {
    let channels = le32(data, 4);
    if channels != 1 && channels != 2 {
        return Err(Malformed::new(4, "DERF channel count is not 1 or 2").into());
    }
    let data_size = le32(data, 8);
    Ok(DerfHeader {
        channels,
        data_size,
        sample_rate: SAMPLE_RATE,
        block_align: 1,
        duration_samples: data_size / channels,
        data_offset: HEADER_SIZE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DERF header with the given channel count and data size.
    fn header(channels: u32, data_size: u32) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&data_size.to_le_bytes());
        out
    }

    #[test]
    fn mono_and_stereo_match_the_reference() {
        // ffprobe: derf_dpcm, sample_rate=22050; mono duration_ts=16384 for 16384 data bytes, stereo duration_ts=8192
        let mono = parse(&header(1, 16_384)).unwrap();
        assert_eq!(
            (mono.duration_samples, mono.sample_rate, mono.block_align),
            (16_384, 22_050, 1)
        );
        assert_eq!(parse(&header(2, 16_384)).unwrap().duration_samples, 8_192);
    }

    #[test]
    fn channel_counts_other_than_one_or_two_are_refused() {
        // The reference refuses channels 0 and 3 (probe and forced -f derf alike)
        assert!(parse(&header(0, 16_384)).is_err());
        assert!(parse(&header(3, 16_384)).is_err());
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn probe_needs_the_magic_and_a_channel_count_of_one_or_two() {
        assert_eq!(probe_score(&header(1, 1)), PROBE_SCORE);
        assert_eq!(probe_score(&header(2, 1)), PROBE_SCORE);
        assert_eq!(probe_score(&header(3, 1)), 0);
        assert_eq!(probe_score(b"DERX\x01\x00\x00\x00"), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
