// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the AFC header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/afc.c @ 1041abdc962f

//! The AFC header: what `afc_read_header` (`libavformat/afc.c`) makes of an AFC file, which holds ADPCM AFC audio.
//! **Not wired** into `sme probe` yet.
//!
//! The reader has no probe: AFC files are opened by their `.afc` extension only. The header is big-endian: the data
//! size at 0 (the audio ends at that value plus 32), the duration in samples at 4 and the sample rate (16 bits) at 8.
//! The stream is stereo `adpcm_afc`, its extradata is one byte holding `8 * channels`, and the audio starts at 32.
//!
//! **Differences** from the reader:
//! - A sample rate of zero is refused: the reference's `ffprobe` 8.1.3 fails with "Invalid sample rate: 0" (measured).
//! - Every read past the end of the input gives zero, as `avio_rb32` does at end of file. A file cut inside the header
//!   therefore has zero fields; the port accepts the same bytes the reader does, as `ffprobe` does for a 20-byte file.
//! - The reader's packet reading (`18 * 128` bytes per packet up to the data end) is not ported.

use crate::malformed::Malformed;

/// The channel count the reader sets: stereo.
pub const CHANNELS: u32 = 2;
/// The data offset: the audio starts after the 32-byte header.
pub const DATA_OFFSET: u64 = 32;
/// The codec name.
pub const CODEC_NAME: &str = "adpcm_afc";
/// The extradata byte: `8 * channels`.
pub const EXTRADATA_BYTE: u8 = 8 * CHANNELS as u8;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AfcHeader {
    /// Channels: [`CHANNELS`].
    pub channels: u32,
    /// Sample rate in Hz (16 bits, not zero).
    pub sample_rate: u32,
    /// The duration in samples as the header states it (`st->duration`, no check).
    pub duration: u32,
    /// The byte the reader keeps as extradata: [`EXTRADATA_BYTE`].
    pub extradata: u8,
    /// Where the audio ends: the data size at 0 plus 32 (the reader's `data_end`).
    pub data_end: u64,
    /// Where the audio starts: [`DATA_OFFSET`].
    pub data_offset: u64,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_rb32` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = data.get(at..) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn be16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(read_bytes::<2>(data, at))
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// Parses the AFC header.
///
/// # Errors
///
/// [`Malformed`] when the sample rate is zero.
pub fn parse(data: &[u8]) -> Result<AfcHeader, Malformed> {
    let sample_rate = u32::from(be16(data, 8));
    if sample_rate == 0 {
        return Err(Malformed::new(8, "AFC sample rate is zero"));
    }
    Ok(AfcHeader {
        channels: CHANNELS,
        sample_rate,
        duration: be32(data, 4),
        extradata: EXTRADATA_BYTE,
        data_end: u64::from(be32(data, 0)) + 32,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An AFC header with the given data size, duration and rate, and `len` bytes.
    fn file(size: u32, duration: u32, rate: u16, len: usize) -> Vec<u8> {
        let mut out = vec![0x5Du8; len.max(32)];
        out[0..4].copy_from_slice(&size.to_be_bytes());
        out[4..8].copy_from_slice(&duration.to_be_bytes());
        out[8..10].copy_from_slice(&rate.to_be_bytes());
        out
    }

    #[test]
    fn header_reads_rate_duration_and_the_data_end() {
        let header = parse(&file(4608, 4096, 22_050, 0x100)).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.duration, 4096);
        assert_eq!(header.extradata, 16);
        assert_eq!(header.data_end, 4608 + 32);
        assert_eq!(header.data_offset, 32);
    }

    #[test]
    fn a_zero_rate_is_refused() {
        assert!(parse(&file(4608, 4096, 0, 0x100)).is_err());
    }

    #[test]
    fn a_header_cut_inside_its_fields_reads_zeros_for_them() {
        let bytes = file(4608, 4096, 22_050, 0x100);
        assert!(parse(&bytes[..10]).is_ok(), "rate complete: accepted");
        assert!(parse(&bytes[..9]).is_ok(), "first rate byte kept: 0x5600, not zero");
        assert!(
            parse(&bytes[..8]).is_err(),
            "rate cut before its first byte: zero rate refused"
        );
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
