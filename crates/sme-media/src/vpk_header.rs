// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the VPK header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/vpk.c @ 1041abdc962f

//! The VPK header: what `vpk_probe` and `vpk_read_header` (`libavformat/vpk.c`) make of a Sony PS2 VPK audio
//! file. **Not wired** into `sme probe` yet.
//!
//! The header is little-endian: the duration in units of 16 bytes at 4 (the reader stores it as `duration * 28 / 16`
//! samples), the data offset at 8, the block align at 12, the sample rate at 16 and the channel count at 20. The reader
//! then works out the samples per block, the number of blocks and the size of the last block, and skips to the data
//! offset (which must be at least 24, the end of the fields). The audio is PlayStation ADPCM.
//!
//! **Differences** from the reader:
//! - The probe compares the little-endian value of the first four bytes with the big-endian tag `VPK ` (the reader's
//!   `MKBETAG`), as `vpk_probe` does. So the bytes that pass are `20 4B 50 56` (` KPV`), not the text `VPK `; this is
//!   ported as the reader has it.
//! - The duration product is unsigned 32-bit arithmetic in the reader and wraps here with `wrapping_mul`.
//! - Every read past the end of the input gives zero, as `avio_rl32` does at end of file.
//! - The packet reader and the seek are not ported; they belong with the packet work.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The tag `VPK ` as `MKBETAG` builds it, compared with the little-endian read at byte 0 (see the module notes).
pub const PROBE_TAG: u32 = u32::from_be_bytes(*b"VPK ");
/// The first byte after the fixed fields: the offset must be at least this (`avio_tell` after the channel count).
pub const FIELDS_END: u64 = 24;
/// The largest value a C `int` holds: the reader refuses the rate, block align and channels above it (a negative int).
const MAX_INT: u32 = i32::MAX as u32;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VpkHeader {
    /// The duration the reader stores in `st->duration`: `duration * 28 / 16` in unsigned 32-bit arithmetic.
    pub duration: u32,
    /// Channels, 1 to `i32::MAX`.
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// Block align in bytes, 1 to `i32::MAX`.
    pub block_align: u32,
    /// Samples per block: `(block_align / channels) * 28 / 16`, positive.
    pub samples_per_block: u32,
    /// Number of blocks: `(duration + samples_per_block - 1) / samples_per_block`.
    pub block_count: u32,
    /// Bytes in the last block: `(duration % samples_per_block) * 16 * channels / 28`.
    pub last_block_size: u32,
    /// Where the audio starts (the reader's data offset).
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

/// A value the reader keeps in a C `int` and requires to be positive: 1 to `i32::MAX`.
fn positive_int(raw: u32) -> Option<u32> {
    (1..=MAX_INT).contains(&raw).then_some(raw)
}

/// The probe score: [`PROBE_SCORE`] when the first four bytes read as [`PROBE_TAG`]; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if le32(data, 0) == PROBE_TAG { PROBE_SCORE } else { 0 }
}

/// Parses the VPK header.
///
/// # Errors
///
/// [`Malformed`] when the block align, sample rate or channel count is not 1 to `i32::MAX`, when the samples per block
/// is not positive, or when the data offset is below [`FIELDS_END`]. A file cut inside the fields gives zeros for the cut
/// fields, which the same checks refuse.
pub fn parse(data: &[u8]) -> Result<VpkHeader, Malformed> {
    // The reader computes `duration * 28 / 16` on an unsigned int, so the product wraps at 32 bits.
    let duration = le32(data, 4).wrapping_mul(28) / 16;
    let offset = u64::from(le32(data, 8));
    let block_align = positive_int(le32(data, 12)).ok_or(Malformed::new(12, "VPK block align not positive"))?;
    let sample_rate = positive_int(le32(data, 16)).ok_or(Malformed::new(16, "VPK sample rate not positive"))?;
    let channels = positive_int(le32(data, 20)).ok_or(Malformed::new(20, "VPK channel count not positive"))?;

    // `(block_align / channels) * 28 / 16` in 64 bits. The per-channel value is below 2^31, so the result is below
    // 2^32 and the reader's truncation to a C `int` turns exactly the values above `i32::MAX` negative.
    let per_channel = u64::from(block_align / channels);
    let spb_wide = per_channel.saturating_mul(28) / 16;
    let samples_per_block = u32::try_from(spb_wide)
        .ok()
        .and_then(positive_int)
        .ok_or(Malformed::new(12, "VPK samples per block not positive"))?;
    let spb = u64::from(samples_per_block);

    let block_count = u32::try_from((u64::from(duration) + spb.saturating_sub(1)) / spb)
        .map_err(|_| Malformed::new(4, "VPK block count out of range"))?;
    let last_block_size = (u64::from(duration) % spb)
        .checked_mul(16)
        .and_then(|v| v.checked_mul(u64::from(channels)))
        .map(|v| v / 28)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or(Malformed::new(4, "VPK last block size out of range"))?;

    if offset < FIELDS_END {
        return Err(Malformed::new(8, "VPK data offset inside the fields"));
    }
    Ok(VpkHeader {
        duration,
        channels,
        sample_rate,
        block_align,
        samples_per_block,
        block_count,
        last_block_size,
        data_offset: offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A VPK header with the given fields (the offset is 0x800 unless given).
    fn file(duration: u32, offset: u32, block_align: u32, rate: u32, channels: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"VPK ");
        out.extend_from_slice(&duration.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.resize(0x800, 0);
        out
    }

    #[test]
    fn probe_accepts_the_bytes_the_reader_accepts() {
        // MKBETAG('V','P','K',' ') compared with the little-endian read: the file bytes are 20 4B 50 56.
        assert_eq!(probe_score(&[0x20, 0x4B, 0x50, 0x56]), PROBE_SCORE);
        assert_eq!(probe_score(b"VPK "), 0);
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn header_derives_samples_blocks_and_last_block() {
        // duration 160 -> 280 samples; block align 32 on 2 channels -> 28 samples per block; 10 blocks, last block 0.
        let header = parse(&file(160, 0x800, 32, 22_050, 2)).expect("header");
        assert_eq!(header.duration, 280);
        assert_eq!(
            (header.channels, header.sample_rate, header.block_align),
            (2, 22_050, 32)
        );
        assert_eq!(header.samples_per_block, 28);
        assert_eq!(header.block_count, 10);
        assert_eq!(header.last_block_size, 0);
        assert_eq!(header.data_offset, 0x800);
    }

    #[test]
    fn partial_last_block_has_its_own_size() {
        // duration 170 -> 297 samples; 297 % 28 = 17, so the last block is 17 * 16 * 2 / 28 = 19 bytes.
        let header = parse(&file(170, 0x800, 32, 22_050, 2)).expect("header");
        assert_eq!(header.duration, 297);
        assert_eq!(header.block_count, 11);
        assert_eq!(header.last_block_size, 19);
    }

    #[test]
    fn duration_product_wraps_at_32_bits_as_the_reader_does() {
        // 0x1000_0000 * 28 wraps to 0xC000_0000 in unsigned 32-bit arithmetic; divided by 16 that is 201326592.
        let header = parse(&file(0x1000_0000, 0x800, 32, 22_050, 2)).expect("header");
        assert_eq!(header.duration, 201_326_592);
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(160, 0x800, 0, 22_050, 2)).is_err(), "block align zero");
        assert!(
            parse(&file(160, 0x800, 32, 0x8000_0000, 2)).is_err(),
            "rate negative as a C int"
        );
        assert!(parse(&file(160, 0x800, 32, 22_050, 0)).is_err(), "channels zero");
        assert!(
            parse(&file(160, 0x800, 1, 22_050, 2)).is_err(),
            "block align below the channel count: no samples per block"
        );
        assert!(
            parse(&file(160, 16, 32, 22_050, 2)).is_err(),
            "offset inside the fields"
        );
        assert!(
            parse(&file(160, 24, 32, 22_050, 2)).is_ok(),
            "offset at the end of the fields"
        );
    }

    #[test]
    fn a_cut_header_is_refused() {
        let bytes = file(160, 0x800, 32, 22_050, 2);
        assert!(
            parse(&bytes[..16]).is_err(),
            "cut before the rate: the zero rate is refused"
        );
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
