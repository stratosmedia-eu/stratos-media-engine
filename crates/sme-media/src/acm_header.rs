// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Interplay ACM header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/acm.c @ 1041abdc962f

//! The Interplay ACM header: what `acm_probe` and `acm_read_header` (`libavformat/acm.c`) make of an ACM file,
//! which holds Interplay ACM audio. **Not wired** into `sme probe` yet.
//!
//! The probe needs the big-endian value `0x97280301` at 0; its score is `AVPROBE_SCORE_MAX / 3 * 2` (66). The reader
//! keeps the first 14 bytes as extradata, and reads the sample count (32 bits, at 4), the channel count (16 bits, at 8)
//! and the sample rate (16 bits, at 10), all little-endian. The duration is the sample count divided by the channels.
//! The packets start after the 14 bytes.
//!
//! **Differences** from the reader:
//! - The reader refuses a channel count or rate of zero; the port also refuses a channel count above 512, which the
//!   reference's `ffprobe` 8.1.3 refuses too (513, 1024 and 65535 fail; 512 opens, measured on 16 to 512).
//! - A file shorter than 14 bytes is refused: the reader's extradata read fails (the reference fails on 12 bytes).
//! - The reader's packet reading is not ported.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The magic the probe checks: `0x97280301`, big-endian, at 0.
pub const MAGIC: u32 = 0x9728_0301;
/// The extradata size the reader takes: the first 14 bytes.
pub const EXTRADATA_LEN: usize = 14;
/// The most channels the reference opens: 512 (`FF_SANE_NB_CHANNELS`; 513 fails, measured).
pub const MAX_CHANNELS: u32 = 512;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcmHeader {
    /// Channels, 1 to [`MAX_CHANNELS`].
    pub channels: u32,
    /// Sample rate in Hz, 1 to 65535.
    pub sample_rate: u32,
    /// The duration in samples: the sample count at 4 divided by the channels (`st->duration`).
    pub duration: u64,
    /// Where the packets start: [`EXTRADATA_LEN`].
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

/// The probe score: [`PROBE_SCORE`] when the big-endian value at 0 is [`MAGIC`]; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if u32::from_be_bytes(read_bytes::<4>(data, 0)) == MAGIC {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the ACM header.
///
/// # Errors
///
/// [`Malformed`] when the file is shorter than [`EXTRADATA_LEN`] bytes, the channel count is zero or above
/// [`MAX_CHANNELS`], or the sample rate is zero.
pub fn parse(data: &[u8]) -> Result<AcmHeader, Malformed> {
    if data.len() < EXTRADATA_LEN {
        return Err(Malformed::new(
            data.len() as u64,
            "ACM file ends inside the 14-byte header",
        ));
    }
    let channels = u32::from(le16(data, 8));
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Malformed::new(8, "ACM channel count out of range 1 to 512"));
    }
    let sample_rate = u32::from(le16(data, 10));
    if sample_rate == 0 {
        return Err(Malformed::new(10, "ACM sample rate is zero"));
    }
    Ok(AcmHeader {
        channels,
        sample_rate,
        duration: u64::from(le32(data, 4) / channels),
        data_offset: EXTRADATA_LEN as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ACM header with the given samples, channels and rate, and `len` bytes.
    fn file(samples: u32, channels: u16, rate: u16, len: usize) -> Vec<u8> {
        let mut out = vec![0x3Cu8; len.max(EXTRADATA_LEN)];
        out[0..4].copy_from_slice(&[0x97, 0x28, 0x03, 0x01]);
        out[4..8].copy_from_slice(&samples.to_le_bytes());
        out[8..10].copy_from_slice(&channels.to_le_bytes());
        out[10..12].copy_from_slice(&rate.to_le_bytes());
        out
    }

    #[test]
    fn stereo_header_reads_channels_rate_and_duration() {
        let header = parse(&file(132_300, 2, 44_100, 0x100)).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.duration, 66_150, "samples divided by the channels");
        assert_eq!(header.data_offset, 14);
    }

    #[test]
    fn probe_needs_the_big_endian_magic() {
        assert_eq!(probe_score(&file(1, 1, 22_050, 0x100)), PROBE_SCORE);
        let mut little = file(1, 1, 22_050, 0x100);
        little[0..4].copy_from_slice(&[0x01, 0x03, 0x28, 0x97]);
        assert_eq!(probe_score(&little), 0, "little-endian magic");
        assert_eq!(probe_score(&[0x97, 0x28]), 0);
    }

    #[test]
    fn channel_and_rate_refusals_follow_the_reader_and_the_reference() {
        assert!(parse(&file(1000, 0, 22_050, 0x100)).is_err(), "zero channels");
        assert!(parse(&file(1000, 2, 0, 0x100)).is_err(), "rate zero");
        assert!(parse(&file(1000, 512, 22_050, 0x100)).is_ok(), "512 channels");
        assert!(parse(&file(1000, 513, 22_050, 0x100)).is_err(), "513 channels");
    }

    #[test]
    fn a_header_shorter_than_fourteen_bytes_is_refused() {
        let bytes = file(1000, 2, 22_050, 0x100);
        assert!(parse(&bytes[..12]).is_err(), "12 bytes");
        assert!(parse(&bytes[..14]).is_ok(), "14 bytes");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
