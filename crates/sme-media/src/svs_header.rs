// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2020 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Square SVS header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/svs.c @ 1041abdc962f

//! The Square SVS header: what `svs_probe` and `svs_read_header` (`libavformat/svs.c`) make of an SVS file.
//! **Not wired** into `sme probe` yet.
//!
//! The probe needs at least 32 bytes, the tag `SVS` and a zero byte at 0, and a non-zero pitch at 16. The pitch is a
//! little-endian 32-bit value; the sample rate is `pitch * 48000 / 4096`, rounded up. The audio is stereo `adpcm_psx`
//! with a block align of 32 bytes, and it starts at byte 32. The duration is that of the file without its 32-byte
//! header, counted in PSX blocks of 16 bytes per channel (28 samples each).
//!
//! **Differences** from the reader:
//! - The reader stores the rate in a C `int`, so a rate above `i32::MAX` wraps. The port refuses it instead: a wrong
//!   answer is worse than a fallback. A pitch of zero (rate zero) is refused too; the reader gives an unusable timebase.
//! - The reader sets the duration only when the input is seekable (every file is). The duration is also a C `int`
//!   computed from the file size, so a file of `i32::MAX` bytes or more is refused.
//! - The reader's packet reading (`av_get_packet` in blocks of 8192 bytes) is not ported.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3`.
pub const PROBE_SCORE: u8 = 33;
/// The shortest input the probe accepts (`buf_size < 32` is refused).
pub const MIN_PROBE_LEN: usize = 32;
/// The tag at bytes 0 to 3: `SVS` and a zero byte.
pub const MAGIC: [u8; 4] = *b"SVS\0";
/// Where the pitch is (`avio_skip(16)`, then `avio_rl32`).
pub const PITCH_AT: usize = 16;
/// The header size: the audio starts here (the reader skips 12 more bytes after the pitch).
pub const HEADER_LEN: usize = 32;
/// The sample rate the pitch scales: `pitch * 48000 / 4096`.
pub const PITCH_RATE_NUMERATOR: u64 = 48_000;
/// The divisor of the pitch scale.
pub const PITCH_RATE_DENOMINATOR: u64 = 4096;
/// The block align of the stream: 32 bytes (two channels of PSX ADPCM).
pub const BLOCK_ALIGN: u32 = 32;
/// The channel count the reader sets: stereo.
pub const CHANNELS: u32 = 2;
/// Bytes per PSX block across both channels: 16 bytes per channel.
pub const PSX_BLOCK_BYTES: i32 = 16 * 2;
/// Samples per PSX block of one channel (`frame_bytes * 28` in the reader).
pub const PSX_SAMPLES_PER_BLOCK: i32 = 28;
/// The codec name.
pub const CODEC_NAME: &str = "adpcm_psx";

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SvsHeader {
    /// Sample rate in Hz: `ceil(pitch * 48000 / 4096)`, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// Channels: [`CHANNELS`].
    pub channels: u32,
    /// Block align: [`BLOCK_ALIGN`].
    pub block_align: u32,
    /// The duration in samples, from the file size without the header (zero for a file of 32 bytes or less).
    pub duration: u32,
    /// Where the audio starts: [`HEADER_LEN`].
    pub data_offset: u64,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_r8` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = data.get(at..) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the input is at least [`MIN_PROBE_LEN`] bytes, `SVS` and a zero byte are at 0,
/// and the pitch is not zero; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < MIN_PROBE_LEN {
        return 0;
    }
    if read_bytes::<4>(data, 0) != MAGIC || le32(data, PITCH_AT) == 0 {
        return 0;
    }
    PROBE_SCORE
}

/// Parses the SVS header.
///
/// # Errors
///
/// [`Malformed`] when the pitch is zero or scales to a rate above `i32::MAX`, or when the file is `i32::MAX` bytes or
/// more (the reader's duration is a C `int`).
pub fn parse(data: &[u8]) -> Result<SvsHeader, Malformed> {
    let pitch = u64::from(le32(data, PITCH_AT));
    let rate = (pitch * PITCH_RATE_NUMERATOR).div_ceil(PITCH_RATE_DENOMINATOR);
    if rate == 0 {
        return Err(Malformed::new(PITCH_AT as u64, "SVS pitch is zero"));
    }
    let max_rate = u64::try_from(i32::MAX).unwrap_or(0);
    if rate > max_rate {
        return Err(Malformed::new(PITCH_AT as u64, "SVS sample rate above i32::MAX"));
    }
    let sample_rate = u32::try_from(rate).unwrap_or(0);

    let frame_bytes = data.len().saturating_sub(HEADER_LEN);
    let frame_bytes =
        i32::try_from(frame_bytes).map_err(|_| Malformed::new(0, "SVS file of i32::MAX bytes or more"))?;
    // `get_audio_frame_duration`: PSX ADPCM counts 28 samples per block of 16 bytes per channel; nothing for zero bytes.
    let duration = if frame_bytes > 0 {
        u32::try_from((frame_bytes / PSX_BLOCK_BYTES) * PSX_SAMPLES_PER_BLOCK).unwrap_or(0)
    } else {
        0
    };

    Ok(SvsHeader {
        sample_rate,
        channels: CHANNELS,
        block_align: BLOCK_ALIGN,
        duration,
        data_offset: HEADER_LEN as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An SVS file of `len` bytes with the given pitch.
    fn file(pitch: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(HEADER_LEN)];
        out[0..4].copy_from_slice(&MAGIC);
        out[PITCH_AT..PITCH_AT + 4].copy_from_slice(&pitch.to_le_bytes());
        out
    }

    #[test]
    fn pitch_4096_is_48000_hz_and_the_fields_are_fixed() {
        let header = parse(&file(4096, 32 + 32 * 10)).expect("header");
        assert_eq!(header.sample_rate, 48_000);
        assert_eq!((header.channels, header.block_align), (2, 32));
        assert_eq!(header.duration, 280, "10 blocks of 28 samples");
        assert_eq!(header.data_offset, 32);
    }

    #[test]
    fn the_rate_rounds_up() {
        assert_eq!(parse(&file(2048, 64)).expect("header").sample_rate, 24_000);
        assert_eq!(
            parse(&file(1, 64)).expect("header").sample_rate,
            12,
            "48000 / 4096 rounds up to 12"
        );
    }

    #[test]
    fn zero_pitch_and_rates_above_i32_max_are_refused() {
        assert!(parse(&file(0, 64)).is_err(), "pitch zero");
        assert!(parse(&file(u32::MAX, 64)).is_err(), "rate above i32::MAX");
    }

    #[test]
    fn duration_is_zero_for_a_file_no_longer_than_the_header() {
        assert_eq!(parse(&file(4096, 32)).expect("header").duration, 0);
        assert_eq!(
            parse(&file(4096, 40)).expect("header").duration,
            0,
            "8 bytes: no whole block"
        );
        assert_eq!(
            parse(&file(4096, 64)).expect("header").duration,
            28,
            "32 bytes: one block"
        );
    }

    #[test]
    fn probe_needs_the_tag_the_length_and_a_pitch() {
        assert_eq!(probe_score(&file(4096, 64)), PROBE_SCORE);
        assert_eq!(probe_score(&file(4096, 64)[..31]), 0, "shorter than 32");
        assert_eq!(probe_score(&file(0, 64)), 0, "pitch zero");
        let mut no_tag = file(4096, 64);
        no_tag[3] = b'X';
        assert_eq!(probe_score(&no_tag), 0, "SVS tag missing");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
