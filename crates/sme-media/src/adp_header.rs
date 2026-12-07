// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2013 James Almer
// Copyright (c) Stratos Contributors. Modified: ported the Nintendo ADP header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/adp.c @ 1041abdc962f

//! The Nintendo ADP header: what `adp_probe` and `adp_read_header` (`libavformat/adp.c`) make of an ADP file, which
//! holds DTK ADPCM audio. **Not wired** into `sme probe` yet.
//!
//! ADP has no header: the stream is fixed, stereo `adpcm_dtk` at 48000 Hz, and its duration is what
//! `av_get_audio_frame_duration2` gives for the whole file size: `(size / 32) * 28` samples (16 bytes per channel per
//! block, 28 samples per block), with a file of 32 bytes or less giving 0. The probe checks the data in 32-byte blocks:
//! the first two bytes of each block must repeat at bytes 2 and 3, and the first byte must change at least twice.
//!
//! **Differences** from the reader:
//! - The reader scores a buffer shorter than 260 bytes 1 and a longer one 25. The reference's `ffprobe` 8.1.3 fails on
//!   a 33-byte and a 200-byte file that pass the reader's check (measured: "Invalid data found when processing input"),
//!   so the served probe accepts 260 bytes or more only: [`probe_score`] returns 0 below 260 bytes.
//! - The reader's packets (1024 bytes each) are not ported.

use crate::malformed::Malformed;

/// The probe score for an input of 260 bytes or more: `AVPROBE_SCORE_MAX / 4`.
pub const PROBE_SCORE: u8 = 25;
/// The shortest input the served probe accepts (see the module docs).
pub const MIN_SERVED_PROBE_LEN: usize = 260;
/// The block size the probe checks (32 bytes).
pub const BLOCK: usize = 32;
/// The channel count the reader sets: stereo.
pub const CHANNELS: u32 = 2;
/// The sample rate the reader sets: 48000 Hz.
pub const SAMPLE_RATE: u32 = 48_000;
/// The codec name.
pub const CODEC_NAME: &str = "adpcm_dtk";
/// Bytes per DTK block per channel (`frame_bytes /= 16 * ch`).
pub const BYTES_PER_CHANNEL_BLOCK: i32 = 16;
/// Samples per DTK block (`frame_bytes * 28`).
pub const SAMPLES_PER_BLOCK: i32 = 28;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdpHeader {
    /// Channels: 2.
    pub channels: u32,
    /// Sample rate: 48000.
    pub sample_rate: u32,
    /// The duration in samples for the whole file (`av_get_audio_frame_duration2` on its size).
    pub duration: u64,
}

/// The probe score: 0 below [`MIN_SERVED_PROBE_LEN`] bytes; otherwise the reader's check on the 32-byte blocks (see the
/// module docs), scoring [`PROBE_SCORE`] when at least two of the first bytes change; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < MIN_SERVED_PROBE_LEN {
        return 0;
    }
    let mut changes = 0u32;
    let mut last = 0u8;
    let mut i = 0usize;
    while i + 3 < data.len() {
        let (a, b, c, d) = match (data.get(i), data.get(i + 1), data.get(i + 2), data.get(i + 3)) {
            (Some(a), Some(b), Some(c), Some(d)) => (*a, *b, *c, *d),
            _ => return 0,
        };
        if a != c || b != d {
            return 0;
        }
        if a != last {
            changes += 1;
        }
        last = a;
        i += BLOCK;
    }
    if changes <= 1 { 0 } else { PROBE_SCORE }
}

/// Parses the ADP header: the stream is fixed, and the duration comes from the file size.
///
/// # Errors
///
/// [`Malformed`] when the file is larger than `i32::MAX / 28` blocks can express (the reader's `int` duration bound).
pub fn parse(data: &[u8]) -> Result<AdpHeader, Malformed> {
    let size = i32::try_from(data.len()).map_err(|_| Malformed::new(0, "ADP file larger than i32::MAX bytes"))?;
    let blocks = size / (BYTES_PER_CHANNEL_BLOCK * CHANNELS as i32);
    if blocks > i32::MAX / SAMPLES_PER_BLOCK {
        return Err(Malformed::new(0, "ADP duration does not fit the reader's int"));
    }
    Ok(AdpHeader {
        channels: CHANNELS,
        sample_rate: SAMPLE_RATE,
        duration: u64::try_from((blocks * SAMPLES_PER_BLOCK).max(0)).unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block pattern of `len` bytes where the first byte changes every block through `changes` values.
    fn adp(len: usize, changes: u8) -> Vec<u8> {
        let mut out = vec![0x9Cu8; len];
        for (k, block) in out.chunks_mut(BLOCK).enumerate() {
            let v = (k as u8 % changes) + 1;
            for (j, byte) in [v, 0x40, v, 0x40].into_iter().enumerate() {
                if let Some(dst) = block.get_mut(j) {
                    *dst = byte;
                }
            }
        }
        out
    }

    #[test]
    fn duration_is_the_frame_count_of_the_whole_file() {
        let header = parse(&adp(4096, 3)).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 48_000);
        assert_eq!(header.duration, (4096 / 32) * 28);
        assert_eq!(parse(&adp(1000, 3)).expect("header").duration, 868);
        assert_eq!(parse(&adp(33, 3)).expect("header").duration, 28, "33 bytes: one block");
        assert_eq!(parse(&adp(31, 3)).expect("header").duration, 0, "under one block");
    }

    #[test]
    fn probe_needs_260_bytes_repeating_pairs_and_two_changes() {
        assert_eq!(probe_score(&adp(4096, 3)), PROBE_SCORE);
        assert_eq!(probe_score(&adp(200, 3)), 0, "under the served minimum");
        assert_eq!(probe_score(&adp(4096, 1)), 0, "first byte changes at most once");
        let mut broken = adp(4096, 3);
        broken[2050] ^= 0xFF;
        assert_eq!(probe_score(&broken), 0, "a pair does not repeat");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
