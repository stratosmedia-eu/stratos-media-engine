// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2020 Zixing Liu
// Copyright (c) Stratos Contributors. Modified: ported the MCA header reader to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/mca.c @ 1041abdc962f

//! The MCA header: what `probe` and `read_header` (`libavformat/mca.c`) make of a `MADP` file. **Not wired** into
//! `sme probe` yet.
//!
//! The fixed fields are little-endian: the version (`0x4`), the channel count (`0x8`), the block size (`0xA`), the sample count
//! (`0xC`), the sample rate (`0x10`), the loop start and end (`0x14`, `0x18`), the header size (`0x1C`), the data size (`0x20`)
//! and the metadata count (`0x28`). Versions 4 and below place the audio at the file size less the data size; version 5 stores
//! the audio's offset in the header. The coefficient tables (32 bytes per channel, one every 0x30 bytes) end the header.
//!
//! **Differences** from the reader: a file size the reader cannot get (`avio_size` below zero) is refused here, since the port
//! takes a complete file; the reader's recovery for a version-5 header whose data offset is past the end is refused here too
//! (it is a file-size question only the reader answers).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The highest version the probe answers (`<= 0x5`).
pub const MAX_PROBED_VERSION: u16 = 5;
/// Bytes per channel of a coefficient table, and the stride between them in the header.
pub const COEF_STRIDE: u32 = 0x30;
/// Bytes of the coefficient table the reader keeps per channel.
pub const COEF_BYTES: usize = 32;
/// Bytes per metadata entry in the header.
pub const METADATA_STRIDE: u32 = 0x14;

/// The header of an MCA file, as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McaHeader {
    /// The format version (`0x4`), 0 to 5.
    pub version: u16,
    /// The channel count (never zero).
    pub channels: u8,
    /// The block size in bytes per channel (`0xA`).
    pub block_size: u16,
    /// Samples per block: `(block_size * 14) >> 3` (at least 1).
    pub samples_per_block: u32,
    /// The number of whole blocks: `sample count / samples per block` (at least 1).
    pub block_count: u32,
    /// The total sample count (the stream duration).
    pub sample_count: u32,
    /// The sample rate (positive as a C `int`).
    pub sample_rate: u32,
    /// The loop start in samples, as stored (the `loop_start` metadata is this times the time base).
    pub loop_start: u32,
    /// The loop end in samples, as stored.
    pub loop_end: u32,
    /// The metadata count (`0x28`; zero for versions 3 and below).
    pub metadata_count: u16,
    /// The offset of the ADPCM audio.
    pub data_start: u64,
    /// The coefficient table of each channel (32 bytes).
    pub coefficients: Vec<[u8; COEF_BYTES]>,
}

/// The probe score: [`PROBE_SCORE`] for `MADP` with a version of at most 5 at 4; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let version = data
        .get(4..6)
        .and_then(|bytes| <[u8; 2]>::try_from(bytes).ok())
        .map(u16::from_le_bytes);
    match (data.get(..4), version) {
        (Some(b"MADP"), Some(version)) if version <= MAX_PROBED_VERSION => PROBE_SCORE,
        _ => 0,
    }
}

fn le16(data: &[u8], at: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(at..at.checked_add(2)?)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn le32(data: &[u8], at: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Parse the MCA header of a complete file.
///
/// # Errors
///
/// [`Malformed`] at the offset of the first field the reader refuses: a file that is not `MADP` at version 0 to 5, a zero
/// channel count, a block size that gives no samples per block, a sample count below one block, a sample rate that is not a
/// positive `int`, a loop start above the loop end, a header too short for its coefficient tables or metadata, a version
/// above 5, a version-5 data offset outside the header, and a data size larger than the file.
pub fn parse(data: &[u8]) -> Result<McaHeader, Malformed> {
    let short = |at: usize| Malformed::new(u64::try_from(at).unwrap_or(u64::MAX), "truncated MCA header");
    if probe_score(data) == 0 {
        return Err(Malformed::new(0, "not an MCA file this reader probes"));
    }
    let file_size = u64::try_from(data.len()).unwrap_or(u64::MAX);
    let version = le16(data, 0x4).ok_or_else(|| short(4))?;
    let channels = *data.get(0x8).ok_or_else(|| short(8))?;
    let block_size = le16(data, 0xA).ok_or_else(|| short(0xA))?;
    let sample_count = le32(data, 0xC).ok_or_else(|| short(0xC))?;
    let sample_rate = le32(data, 0x10).ok_or_else(|| short(0x10))?;
    let loop_start = le32(data, 0x14).ok_or_else(|| short(0x14))?;
    let loop_end = le32(data, 0x18).ok_or_else(|| short(0x18))?;
    let mut header_size = le32(data, 0x1C).ok_or_else(|| short(0x1C))?;
    let data_size = le32(data, 0x20).ok_or_else(|| short(0x20))?;
    let mut metadata_count = le16(data, 0x28).ok_or_else(|| short(0x28))?;

    let samples_per_block = (u32::from(block_size) * 14) >> 3;
    if samples_per_block < 1 {
        return Err(Malformed::new(0xA, "MCA block size gives no samples"));
    }
    let block_count = sample_count / samples_per_block;
    if channels == 0
        || i32::try_from(sample_rate).map_or(true, |rate| rate <= 0)
        || loop_start > loop_end
        || block_count < 1
    {
        return Err(Malformed::new(
            0x8,
            "MCA channel, rate, loop or block count out of range",
        ));
    }
    let channels_u32 = u32::from(channels);
    if (32 + 4 + u32::from(block_size)) > (i32::MAX as u32 / channels_u32) {
        return Err(Malformed::new(0xA, "MCA block size overflows the packet"));
    }

    let data_start = if version <= 4 {
        if file_size < u64::from(data_size) {
            return Err(Malformed::new(0x20, "MCA data size larger than the file"));
        }
        let start = file_size - u64::from(data_size);
        // The reference refuses a data start that does not fit its `uint32_t` (`file_size - data_size > UINT32_MAX`).
        let start_u32 = u32::try_from(start).map_err(|_| Malformed::new(0x20, "MCA data start out of range"))?;
        if version <= 3 {
            metadata_count = 0;
            header_size = start_u32;
        }
        start
    } else if version == 5 {
        let needed = COEF_STRIDE * channels_u32 + 4;
        if needed > header_size {
            return Err(Malformed::new(0x1C, "MCA header too short for its data offset"));
        }
        let data_offset = header_size - needed;
        let data_offset = usize::try_from(data_offset).unwrap_or(usize::MAX);
        let stored = le32(data, data_offset).ok_or_else(|| short(data_offset))?;
        let stored_start = u64::from(stored);
        if stored_start + u64::from(data_size) > file_size {
            return Err(Malformed::new(
                0x20,
                "MCA data offset and size pass the end of the file",
            ));
        }
        stored_start
    } else {
        return Err(Malformed::new(4, "MCA version above 5 is not supported"));
    };

    if COEF_STRIDE * channels_u32 + u32::from(metadata_count) * METADATA_STRIDE > header_size {
        return Err(Malformed::new(
            0x28,
            "MCA coefficient tables and metadata pass the header",
        ));
    }
    // The reference computes these offsets in `uint32_t`, which wraps for a header size near 4 GiB; such a file is refused
    // here instead (its coefficient tables would lie far past any header this reader holds).
    let coef_offset = (header_size - COEF_STRIDE * channels_u32)
        .checked_add(u32::from(metadata_count) * METADATA_STRIDE)
        .ok_or_else(|| Malformed::new(0x1C, "MCA coefficient offset overflows"))?;
    let mut coefficients = Vec::with_capacity(usize::from(channels));
    for ch in 0..u32::from(channels) {
        let at = coef_offset
            .checked_add(ch * COEF_STRIDE)
            .and_then(|at| usize::try_from(at).ok())
            .ok_or_else(|| Malformed::new(0x1C, "MCA coefficient offset overflows"))?;
        let bytes = data
            .get(at..)
            .and_then(|rest| rest.get(..COEF_BYTES))
            .ok_or_else(|| short(at))?;
        let mut table = [0u8; COEF_BYTES];
        table.copy_from_slice(bytes);
        coefficients.push(table);
    }

    Ok(McaHeader {
        version,
        channels,
        block_size,
        samples_per_block,
        block_count,
        sample_count,
        sample_rate,
        loop_start,
        loop_end,
        metadata_count,
        data_start,
        coefficients,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header of `header_size` bytes for `channels` channels, the fixed fields, coefficient tables of 0x20 bytes at
    /// `header_size - 0x30 * channels` (plus the metadata), and `data` bytes after the header.
    fn file(version: u16, channels: u8, header_size: u32, sample_count: u32, data_size: u32, data: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; header_size as usize];
        out[0..4].copy_from_slice(b"MADP");
        out[4..6].copy_from_slice(&version.to_le_bytes());
        out[8] = channels;
        out[0xA..0xC].copy_from_slice(&8u16.to_le_bytes()); // block size 8: 14 samples per block
        out[0xC..0x10].copy_from_slice(&sample_count.to_le_bytes());
        out[0x10..0x14].copy_from_slice(&44_100u32.to_le_bytes());
        out[0x14..0x18].copy_from_slice(&0u32.to_le_bytes());
        out[0x18..0x1C].copy_from_slice(&100u32.to_le_bytes());
        out[0x1C..0x20].copy_from_slice(&header_size.to_le_bytes());
        out[0x20..0x24].copy_from_slice(&data_size.to_le_bytes());
        out[0x28..0x2A].copy_from_slice(&0u16.to_le_bytes());
        let coef_offset = header_size as usize - 0x30 * usize::from(channels);
        for ch in 0..usize::from(channels) {
            out[coef_offset + ch * 0x30..coef_offset + ch * 0x30 + 32].fill(ch as u8 + 1);
        }
        if version == 5 {
            let at = header_size as usize - 0x30 * usize::from(channels) - 4;
            out[at..at + 4].copy_from_slice(&header_size.to_le_bytes());
        }
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn version_five_reads_the_stored_data_offset_and_the_tables() {
        let bytes = file(5, 1, 0x80, 1400, 16, &[0; 16]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.version, 5);
        assert_eq!((header.samples_per_block, header.block_count), (14, 100));
        assert_eq!((header.sample_count, header.sample_rate), (1400, 44_100));
        assert_eq!(header.data_start, 0x80);
        assert_eq!(header.coefficients, vec![[1u8; 32]]);
    }

    #[test]
    fn version_four_uses_the_file_size_for_the_data_start() {
        let bytes = file(4, 2, 0xC0, 700, 32, &[0; 32]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.data_start, 0xC0);
        assert_eq!(header.coefficients, vec![[1u8; 32], [2u8; 32]]);
    }

    #[test]
    fn version_three_drops_the_metadata_count() {
        let mut bytes = file(3, 1, 0x80, 700, 16, &[0; 16]);
        bytes[0x28] = 5;
        let header = parse(&bytes).expect("header");
        assert_eq!(header.metadata_count, 0);
    }

    #[test]
    fn a_coefficient_offset_past_u32_is_refused_without_overflow() {
        // Version 4 keeps the stored header size; near 4 GiB plus the metadata the offset no longer fits a `u32`.
        let mut bytes = file(4, 1, 0x80, 1400, 16, &[0; 16]);
        bytes[0x1C..0x20].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        bytes[0x28..0x2A].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(6, 1, 0x80, 1400, 16, &[0; 16])).is_err(), "version 6");
        assert!(parse(&file(5, 0, 0x80, 1400, 16, &[0; 16])).is_err(), "zero channels");
        let mut zero_block = file(5, 1, 0x80, 1400, 16, &[0; 16]);
        zero_block[0xA..0xC].copy_from_slice(&0u16.to_le_bytes());
        assert!(parse(&zero_block).is_err(), "zero block size");
        assert!(
            parse(&file(5, 1, 0x80, 10, 16, &[0; 16])).is_err(),
            "fewer samples than a block"
        );
        let mut loops = file(5, 1, 0x80, 1400, 16, &[0; 16]);
        loops[0x14..0x18].copy_from_slice(&200u32.to_le_bytes());
        assert!(parse(&loops).is_err(), "loop start above loop end");
        assert!(
            parse(&{
                let mut short_header = file(5, 1, 0x80, 1400, 16, &[0; 16]);
                short_header[0x1C..0x20].copy_from_slice(&0x20u32.to_le_bytes());
                short_header
            })
            .is_err(),
            "header too short for the data offset"
        );
        assert!(
            parse(&file(5, 1, 0x80, 1400, 4000, &[0; 16])).is_err(),
            "data past the end"
        );
    }

    #[test]
    fn probe_needs_the_magic_and_a_version_of_at_most_five() {
        assert_eq!(probe_score(&file(5, 1, 0x80, 1400, 16, &[0; 16])), PROBE_SCORE);
        assert_eq!(probe_score(&file(6, 1, 0x80, 1400, 16, &[0; 16])), 0);
        assert_eq!(probe_score(b"MADX\x05\x00"), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
