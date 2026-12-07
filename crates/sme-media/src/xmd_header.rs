// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2023 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Konami XMD header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/xmd.c @ 1041abdc962f

//! The Konami XMD header: what `xmd_probe` and `xmd_read_header` (`libavformat/xmd.c`) make of an XMD file.
//! **Not wired** into `sme probe` yet.
//!
//! The probe needs the tag `xmd` at 0, byte 3 of 1 or 2, a non-zero 16-bit rate at 4 and a non-zero 32-bit size at 6.
//! The reader takes byte 3 as the channel count, so the probe admits one or two channels. The sample rate is the 16-bit
//! value at 4, the size is the 32-bit value at 6, and the stream is `adpcm_xmd` with a block align of `21` bytes per
//! channel. The duration is `(size / block align) * 32` samples. The data starts after the 17-byte header.
//!
//! **Differences** from the reader:
//! - The reference's `ffprobe` 8.1.3 fails to open the decoder for 3, 4, 6 and 8 channels ("Invalid number of
//!   channels", measured), so those counts are refused here, though the reader accepts them.
//! - A zero channel count and a zero rate are refused, as the reader refuses them. Every read past the end of the input
//!   gives zero, as `avio_rl32` does at end of file.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3`.
pub const PROBE_SCORE: u8 = 33;
/// The tag at bytes 0 to 2: `xmd`.
pub const MAGIC: [u8; 3] = *b"xmd";
/// The block align per channel: 21 bytes.
pub const BLOCK_ALIGN_PER_CHANNEL: u32 = 21;
/// The duration unit: 32 samples per block.
pub const SAMPLES_PER_BLOCK: u64 = 32;
/// The data offset: the header is 17 bytes (`skip 3`, channels, rate, size, `skip 7`).
pub const DATA_OFFSET: u64 = 17;
/// The most channels the reference opens: 2 (3, 4, 6 and 8 fail, measured).
pub const MAX_CHANNELS: u8 = 2;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XmdHeader {
    /// Channels: 1 or 2.
    pub channels: u32,
    /// Sample rate in Hz, 1 to 65535.
    pub sample_rate: u32,
    /// Block align: `21 * channels`.
    pub block_align: u32,
    /// The duration in samples: `(size / block align) * 32`.
    pub duration: u64,
    /// Where the audio starts: [`DATA_OFFSET`].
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

/// The probe score: [`PROBE_SCORE`] when `xmd` is at 0, byte 3 is 1 or 2, the rate at 4 and the size at 6 are not zero;
/// else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<3>(data, 0) != MAGIC {
        return 0;
    }
    let version = read_bytes::<1>(data, 3)[0];
    if !(1..=2).contains(&version) || le16(data, 4) == 0 || le32(data, 6) == 0 {
        return 0;
    }
    PROBE_SCORE
}

/// Parses the XMD header.
///
/// # Errors
///
/// [`Malformed`] when the channel count is zero or above [`MAX_CHANNELS`], or the sample rate is zero.
pub fn parse(data: &[u8]) -> Result<XmdHeader, Malformed> {
    let channels = read_bytes::<1>(data, 3)[0];
    if channels == 0 {
        return Err(Malformed::new(3, "XMD channel count is zero"));
    }
    if channels > MAX_CHANNELS {
        return Err(Malformed::new(
            3,
            "XMD channel count above 2 (the reference cannot open the decoder)",
        ));
    }
    let sample_rate = u32::from(le16(data, 4));
    if sample_rate == 0 {
        return Err(Malformed::new(4, "XMD sample rate is zero"));
    }
    let channels = u32::from(channels);
    let block_align = BLOCK_ALIGN_PER_CHANNEL * channels;
    let size = le32(data, 6);
    let duration = u64::from(size / block_align) * SAMPLES_PER_BLOCK;
    Ok(XmdHeader {
        channels,
        sample_rate,
        block_align,
        duration,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An XMD header with the given channels, rate and size, padded to 17 bytes plus a body.
    fn file(channels: u8, rate: u16, size: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(17)];
        out[0..3].copy_from_slice(&MAGIC);
        out[3] = channels;
        out[4..6].copy_from_slice(&rate.to_le_bytes());
        out[6..10].copy_from_slice(&size.to_le_bytes());
        out
    }

    #[test]
    fn stereo_header_reads_every_field() {
        let header = parse(&file(2, 44_100, 21 * 2 * 50 + 13, 0x100)).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.block_align, 42);
        assert_eq!(header.duration, 50 * 32, "13 trailing bytes are no whole block");
        assert_eq!(header.data_offset, 17);
    }

    #[test]
    fn mono_duration_uses_its_own_block_align() {
        let header = parse(&file(1, 22_050, 21 * 100, 0x100)).expect("header");
        assert_eq!(header.block_align, 21);
        assert_eq!(header.duration, 100 * 32);
    }

    #[test]
    fn probe_needs_the_tag_a_channel_count_of_one_or_two_and_nonzero_fields() {
        assert_eq!(probe_score(&file(2, 22_050, 42, 0x100)), PROBE_SCORE);
        assert_eq!(probe_score(&file(3, 22_050, 42, 0x100)), 0, "byte 3 above 2");
        assert_eq!(probe_score(&file(2, 0, 42, 0x100)), 0, "rate zero");
        assert_eq!(probe_score(&file(2, 22_050, 0, 0x100)), 0, "size zero");
        let mut no_tag = file(2, 22_050, 42, 0x100);
        no_tag[0] = b'X';
        assert_eq!(probe_score(&no_tag), 0, "tag missing");
    }

    #[test]
    fn refusals_follow_the_reader_and_the_reference() {
        assert!(parse(&file(0, 22_050, 42, 0x100)).is_err(), "zero channels");
        assert!(parse(&file(3, 22_050, 63, 0x100)).is_err(), "three channels");
        assert!(parse(&file(2, 0, 42, 0x100)).is_err(), "rate zero");
    }

    #[test]
    fn a_zero_size_gives_zero_duration() {
        assert_eq!(parse(&file(2, 22_050, 0, 0x100)).expect("header").duration, 0);
    }

    #[test]
    fn a_cut_header_is_refused() {
        let bytes = file(2, 22_050, 42, 0x100);
        assert!(parse(&bytes[..3]).is_err(), "channel byte missing: zero channels");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
