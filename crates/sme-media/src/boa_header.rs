// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2013 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: ported the Black Ops Audio (BOA) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/boadec.c @ 1041abdc962f

//! The Black Ops Audio (BOA) header: what `probe` and `read_header` (`libavformat/boadec.c`) make of a BOA file,
//! which holds Microsoft ADPCM. **Not wired** into `sme probe` yet.
//!
//! The probe needs at least 2096 bytes and these 32-bit little-endian fields: `1` at 0, a value of at most 100000 at 8
//! (the rate), at most 8 at 12 (the channels), `2096` at 16 (the data offset), non-zero at 21 (the block size), `2096`
//! as 16 bits at 25, and the field at 48 a multiple of the block size at 21. Its score is `AVPROBE_SCORE_EXTENSION`
//! (50). The reader then takes the rate from 8, the channel count from 12 (1 to 512 in the reader), the data offset from
//! 16 and the block size from 21 (positive, at most `INT_MAX / 512`), which it multiplies by the channel count.
//!
//! **Differences** from the reader:
//! - The reference's `ffprobe` 8.1.3 fails to open the decoder for 7 and 8 channels ("Invalid number of channels",
//!   measured on 3, 4, 5, 6, 7 and 8), so the port accepts 1 to 6 channels. The reader accepts up to 512.
//! - A sample rate of zero is refused (the reference fails with "Invalid sample rate: 0"); rates above `i32::MAX` are
//!   refused too (the reader keeps the rate in a C `int`). The probe already refuses rates above 100000.
//! - The duration is not in the header: `ffprobe` derives it from the packets, so it is not reported.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_EXTENSION`.
pub const PROBE_SCORE: u8 = 50;
/// The shortest input the probe accepts (`buf_size < 2096` is refused).
pub const MIN_PROBE_LEN: usize = 2096;
/// The data offset the probe requires at 16, and the 16-bit field it requires at 25.
pub const PROBE_OFFSET: u32 = 2096;
/// The largest rate the probe accepts (`AV_RL32(p->buf + 8) > 100000` is refused).
pub const PROBE_MAX_RATE: u32 = 100_000;
/// The most channels the probe accepts (`AV_RL32(p->buf + 12) > 8` is refused).
pub const PROBE_MAX_CHANNELS: u32 = 8;
/// The most channels the reference opens: 6 (7 and 8 fail, measured).
pub const MAX_CHANNELS: u32 = 6;
/// The reader's largest block size before the channel multiplication (`INT_MAX / FF_SANE_NB_CHANNELS`).
pub const MAX_BLOCK_SIZE: u32 = i32::MAX as u32 / 512;
/// The codec name.
pub const CODEC_NAME: &str = "adpcm_ms";

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoaHeader {
    /// Channels, 1 to [`MAX_CHANNELS`].
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// Block align: the block size at 21 times the channels.
    pub block_align: u32,
    /// Where the audio starts: the data offset at 16 (the reader seeks there).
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

fn le16(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(read_bytes::<2>(data, at))
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the input is at least [`MIN_PROBE_LEN`] bytes and the fields the probe checks
/// hold (see the module docs); else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < MIN_PROBE_LEN {
        return 0;
    }
    let block_size = le32(data, 21);
    let matches = le32(data, 0) == 1
        && le32(data, 8) <= PROBE_MAX_RATE
        && le32(data, 12) <= PROBE_MAX_CHANNELS
        && le32(data, 16) == PROBE_OFFSET
        && block_size != 0
        && le16(data, 25) == 2096
        && le32(data, 48) % block_size == 0;
    if matches { PROBE_SCORE } else { 0 }
}

/// Parses the BOA header.
///
/// # Errors
///
/// [`Malformed`] when the sample rate is zero or above `i32::MAX`, the channel count is zero or above [`MAX_CHANNELS`],
/// or the block size is zero or above [`MAX_BLOCK_SIZE`].
pub fn parse(data: &[u8]) -> Result<BoaHeader, Malformed> {
    let sample_rate = le32(data, 8);
    if sample_rate == 0 || sample_rate > i32::MAX as u32 {
        return Err(Malformed::new(8, "BOA sample rate not usable"));
    }
    let channels = le32(data, 12);
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Malformed::new(12, "BOA channel count out of range 1 to 6"));
    }
    let block_size = le32(data, 21);
    if block_size == 0 || block_size > MAX_BLOCK_SIZE {
        return Err(Malformed::new(21, "BOA block size zero or too large"));
    }
    Ok(BoaHeader {
        channels,
        sample_rate,
        block_align: block_size * channels,
        data_offset: u64::from(le32(data, 16)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A BOA header that the probe accepts, with the given rate, channels and block size.
    fn file(rate: u32, channels: u32, block_size: u32) -> Vec<u8> {
        let mut out = vec![0u8; 0x900];
        out[0..4].copy_from_slice(&1u32.to_le_bytes());
        out[8..12].copy_from_slice(&rate.to_le_bytes());
        out[12..16].copy_from_slice(&channels.to_le_bytes());
        out[16..20].copy_from_slice(&PROBE_OFFSET.to_le_bytes());
        out[21..25].copy_from_slice(&block_size.to_le_bytes());
        out[25..27].copy_from_slice(&2096u16.to_le_bytes());
        out[48..52].copy_from_slice(&2048u32.to_le_bytes());
        out
    }

    #[test]
    fn stereo_header_reads_rate_channels_and_block_align() {
        let header = parse(&file(44_100, 2, 512)).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.block_align, 512 * 2);
        assert_eq!(header.data_offset, 2096);
    }

    #[test]
    fn probe_accepts_the_header_and_refuses_each_checked_field() {
        assert_eq!(probe_score(&file(22_050, 1, 1024)), PROBE_SCORE);
        assert_eq!(probe_score(&file(100_001, 1, 1024)), 0, "rate above the probe's limit");
        assert_eq!(probe_score(&file(22_050, 9, 1024)), 0, "nine channels");
        assert_eq!(probe_score(&file(22_050, 1, 0)), 0, "block size zero");
        let mut offset = file(22_050, 1, 1024);
        offset[16] = 0xD0;
        assert_eq!(probe_score(&offset), 0, "data offset not 2096");
        let mut modulo = file(22_050, 1, 1024);
        modulo[48] = 1;
        assert_eq!(probe_score(&modulo), 0, "field at 48 not a multiple of the block size");
        assert_eq!(probe_score(&file(22_050, 1, 1024)[..2095]), 0, "shorter than 2096");
    }

    #[test]
    fn rate_and_channel_refusals_follow_the_reference() {
        assert!(parse(&file(0, 2, 512)).is_err(), "rate zero");
        assert!(parse(&file(0x8000_0000, 2, 512)).is_err(), "rate above i32::MAX");
        assert!(parse(&file(22_050, 0, 512)).is_err(), "channels zero");
        assert!(parse(&file(22_050, 6, 512)).is_ok(), "six channels");
        assert!(parse(&file(22_050, 7, 512)).is_err(), "seven channels");
    }

    #[test]
    fn block_size_refusals_follow_the_reader() {
        assert!(parse(&file(22_050, 2, 0)).is_err(), "block size zero");
        assert!(
            parse(&file(22_050, 2, MAX_BLOCK_SIZE + 1)).is_err(),
            "block size above INT_MAX / 512"
        );
        assert!(parse(&file(22_050, 2, MAX_BLOCK_SIZE)).is_ok(), "largest block size");
    }

    #[test]
    fn a_cut_header_is_refused() {
        let bytes = file(22_050, 2, 512);
        assert!(parse(&bytes[..10]).is_err(), "the block size is read as zero");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
