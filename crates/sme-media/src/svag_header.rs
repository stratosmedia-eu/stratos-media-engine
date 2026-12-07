// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Konami PS2 SVAG probe and 0x800-byte header reader to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/svag.c @ 1041abdc962f

//! The Konami PS2 SVAG header: what `svag_probe` and `svag_read_header` (`libavformat/svag.c`) make of a file.
//! **Not wired** into `sme probe` yet.
//!
//! An SVAG file starts with `Svag`. The reader skips those four bytes, then reads little-endian words: the data size at 4,
//! the sample rate at 8, the channel count at 12 and the block align per channel at 16. The stream is `adpcm_psx` with block
//! align `align * channels`, starts at offset 0x800, and its duration is `size / (16 * channels) * 28` samples. Packets are
//! `block_align` bytes (`svag_read_packet`).
//!
//! Differences to the reader: the reader reads the words through `avio`, which gives zeros past the end of the file; the same
//! zeros are used here, so a short header fails the checks. The duration keeps the reader's 32-bit unsigned arithmetic
//! (`wrapping_mul`), as C does.

use crate::malformed::{Malformed, Result};

/// Probe score for a file that starts with `Svag`: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The magic at offset 0.
pub const MAGIC: &[u8; 4] = b"Svag";
/// Where the stream starts: the reader skips to 0x800 (`avio_skip(s->pb, 0x800 - avio_tell(s->pb))`).
pub const DATA_OFFSET: usize = 0x800;
/// The most channels the reader accepts.
pub const MAX_CHANNELS: u32 = 8;

/// What the reader makes of an SVAG header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SvagHeader {
    /// The data size as stored.
    pub size: u32,
    /// Sample rate in Hz, positive.
    pub sample_rate: u32,
    /// Channels, 1 to [`MAX_CHANNELS`].
    pub channels: u32,
    /// Block align per channel, positive.
    pub align: u32,
    /// Block align of the stream: `align * channels`.
    pub block_align: u32,
    /// Duration in samples: `size / (16 * channels) * 28` in 32-bit unsigned arithmetic (the reader's wrap is kept).
    pub duration_samples: u32,
    /// Offset of the first byte of the stream: [`DATA_OFFSET`].
    pub data_offset: usize,
}

impl SvagHeader {
    /// The codec name: always `adpcm_psx`.
    pub const fn codec_name(&self) -> &'static str {
        "adpcm_psx"
    }

    /// The size of a packet as `svag_read_packet` asks for it: the block align.
    pub fn packet_size(&self) -> u32 {
        self.block_align
    }
}

/// Reads the little-endian word at `at`. A word past the end reads as zero, as the reader's `avio` reads do.
fn le32(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// The probe score: [`PROBE_SCORE`] when the buffer starts with `Svag`, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) == Some(&MAGIC[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the SVAG header (`svag_read_header`).
///
/// # Errors
///
/// [`Malformed`] when the sample rate is 0 or above `INT_MAX`, when the channel count is 0 or above [`MAX_CHANNELS`], or
/// when the block align is 0 or above `INT_MAX / channels`.
pub fn parse(data: &[u8]) -> Result<SvagHeader> {
    let size = le32(data, 4);
    let sample_rate = le32(data, 8);
    if sample_rate == 0 || sample_rate > i32::MAX as u32 {
        return Err(Malformed::new(8, "SVAG sample rate is not positive").into());
    }
    let channels = le32(data, 12);
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Malformed::new(12, "SVAG channel count out of range").into());
    }
    let duration_samples = (size / (16 * channels)).wrapping_mul(28);
    let align = le32(data, 16);
    if align == 0 || align > i32::MAX as u32 / channels {
        return Err(Malformed::new(16, "SVAG block align out of range").into());
    }
    Ok(SvagHeader {
        size,
        sample_rate,
        channels,
        align,
        block_align: align * channels,
        duration_samples,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An SVAG header with the given words, padded to 0x800 bytes.
    fn header(size: u32, rate: u32, channels: u32, align: u32) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for word in [size, rate, channels, align] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.resize(DATA_OFFSET, 0);
        out
    }

    #[test]
    fn stereo_header_matches_the_reference() {
        // ffprobe: adpcm_psx, channels=2, sample_rate=44100, duration_ts=14336; packets of 32 bytes (512 of them)
        let parsed = parse(&header(16_384, 44_100, 2, 16)).unwrap();
        assert_eq!(parsed.codec_name(), "adpcm_psx");
        assert_eq!(parsed.duration_samples, 14_336);
        assert_eq!(parsed.packet_size(), 32);
    }

    #[test]
    fn mono_and_eight_channel_headers_match_the_reference() {
        // ffprobe: mono 22050 duration_ts=28672 with 16-byte packets; 8 channels 32000 duration_ts=3584 with 128-byte packets
        let mono = parse(&header(16_384, 22_050, 1, 16)).unwrap();
        assert_eq!((mono.duration_samples, mono.packet_size()), (28_672, 16));
        let eight = parse(&header(16_384, 32_000, 8, 16)).unwrap();
        assert_eq!((eight.duration_samples, eight.packet_size()), (3_584, 128));
    }

    #[test]
    fn refused_headers_are_the_references_refusals() {
        // ffprobe on the reference: "Invalid data found when processing input" for rate 0, 9 channels and align 0
        assert!(parse(&header(16_384, 0, 2, 16)).is_err());
        assert!(parse(&header(16_384, 44_100, 9, 16)).is_err());
        assert!(parse(&header(16_384, 44_100, 0, 16)).is_err());
        assert!(parse(&header(16_384, 44_100, 2, 0)).is_err());
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn probe_needs_the_magic() {
        assert_eq!(probe_score(&header(1, 8_000, 1, 16)), PROBE_SCORE);
        assert_eq!(probe_score(b"Svag"), PROBE_SCORE);
        assert_eq!(probe_score(b"Svan"), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
