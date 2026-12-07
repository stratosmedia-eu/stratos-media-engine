// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2016 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Konami PS2 MTAF header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/mtaf.c @ 1041abdc962f

//! The Konami PS2 MTAF header: what `mtaf_probe` and `mtaf_read_header` (`libavformat/mtaf.c`) make of an MTAF
//! file. **Not wired** into `sme probe` yet.
//!
//! The probe needs the file to be at least `0x44` bytes long, the tag `MTAF` at 0 and `HEAD` at `0x40`. The header is
//! little-endian: the duration in samples at `0x5c`, and one byte at `0x61` that counts the stream pairs. The stream has
//! two channels per pair at 48000 Hz, `adpcm_mtaf` audio with a block align of `0x110` bytes per pair, and the data
//! starts at `0x800`.
//!
//! **Differences** from the reader:
//! - The tags are checked by [`probe_score`] only, as the reader's probe does; [`parse`] is called after a match.
//! - Every read past the end of the input gives zero, as `avio_rl32` and `avio_r8` do at end of file. A file cut
//!   before `0x61` therefore has a zero count, which is refused.
//! - A count above 4 (more than 8 channels) is refused. The reader accepts it, but the reference's `ffprobe` 8.1.3
//!   fails to open the stream (measured on counts 5, 6, 9, 16, 17, 32, 33, 64, 128, 200 and 255; counts 1 to 4 open).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The tag at byte 0: `MTAF`.
pub const MAGIC: [u8; 4] = *b"MTAF";
/// The tag at byte `0x40`: `HEAD`.
pub const HEAD_TAG: [u8; 4] = *b"HEAD";
/// The shortest input the probe accepts (`buf_size < 0x44` is refused).
pub const MIN_PROBE_LEN: usize = 0x44;
/// Where the duration in samples is (`avio_skip(0x5c)`, then `avio_rl32`).
pub const DURATION_AT: usize = 0x5c;
/// Where the stream-pair count is (after the duration and one skipped byte).
pub const COUNT_AT: usize = 0x61;
/// The data offset (`avio_seek(pb, 0x800, SEEK_SET)`).
pub const DATA_OFFSET: u64 = 0x800;
/// The sample rate the reader sets.
pub const SAMPLE_RATE: u32 = 48_000;
/// The block align per stream pair: `0x110` bytes for two channels, so `0x110 * count` in all.
pub const BLOCK_ALIGN_PER_PAIR: u32 = 0x110;
/// The most stream pairs the port serves: 4 pairs, 8 channels. The reference refuses more (see the module docs).
pub const MAX_STREAM_COUNT: u8 = 4;
/// The codec name.
pub const CODEC_NAME: &str = "adpcm_mtaf";

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MtafHeader {
    /// The stream-pair count from byte `0x61` (1 to [`MAX_STREAM_COUNT`]).
    pub stream_count: u8,
    /// Channels: two per stream pair.
    pub channels: u32,
    /// Sample rate: [`SAMPLE_RATE`].
    pub sample_rate: u32,
    /// The duration in samples as the header states it (`st->duration`, no check).
    pub duration: u32,
    /// Block align: `0x110 * stream_count`.
    pub block_align: u32,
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

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the input is at least [`MIN_PROBE_LEN`] bytes, `MTAF` is at 0 and `HEAD` at
/// `0x40`; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < MIN_PROBE_LEN {
        return 0;
    }
    if read_bytes::<4>(data, 0) == MAGIC && read_bytes::<4>(data, 0x40) == HEAD_TAG {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the MTAF header.
///
/// # Errors
///
/// [`Malformed`] when the stream-pair count is zero or above [`MAX_STREAM_COUNT`]. The reader refuses zero, and the
/// reference's `ffprobe` refuses zero and the counts above 4 (measured). A file cut before byte `0x61` has a zero count.
pub fn parse(data: &[u8]) -> Result<MtafHeader, Malformed> {
    let stream_count = read_bytes::<1>(data, COUNT_AT)[0];
    if stream_count == 0 {
        return Err(Malformed::new(COUNT_AT as u64, "MTAF stream count is zero"));
    }
    if stream_count > MAX_STREAM_COUNT {
        return Err(Malformed::new(
            COUNT_AT as u64,
            "MTAF stream count above 4 pairs (8 channels)",
        ));
    }
    let count = u32::from(stream_count);
    Ok(MtafHeader {
        stream_count,
        channels: 2 * count,
        sample_rate: SAMPLE_RATE,
        duration: le32(data, DURATION_AT),
        block_align: BLOCK_ALIGN_PER_PAIR * count,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MTAF header of `len` bytes with the given duration and stream-pair count.
    fn file(duration: u32, count: u8, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(0x62)];
        out[0..4].copy_from_slice(&MAGIC);
        out[0x40..0x44].copy_from_slice(&HEAD_TAG);
        out[DURATION_AT..DURATION_AT + 4].copy_from_slice(&duration.to_le_bytes());
        out[COUNT_AT] = count;
        out
    }

    #[test]
    fn header_reads_duration_count_and_block_align() {
        let header = parse(&file(96_000, 1, 0x900)).expect("header");
        assert_eq!(header.stream_count, 1);
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 48_000);
        assert_eq!(header.duration, 96_000);
        assert_eq!(header.block_align, 0x110);
        assert_eq!(header.data_offset, 0x800);
    }

    #[test]
    fn block_align_and_channels_grow_with_the_pair_count() {
        let header = parse(&file(1_000, 3, 0x900)).expect("header");
        assert_eq!(header.channels, 6);
        assert_eq!(header.block_align, 0x110 * 3);
        let max = parse(&file(1_000, MAX_STREAM_COUNT, 0x900)).expect("header");
        assert_eq!(max.channels, 8);
        assert_eq!(max.block_align, 0x110 * 4);
    }

    #[test]
    fn counts_above_four_pairs_are_refused() {
        assert!(parse(&file(1_000, 5, 0x900)).is_err(), "5 pairs");
        assert!(parse(&file(1_000, 255, 0x900)).is_err(), "255 pairs");
    }

    #[test]
    fn probe_needs_both_tags_and_the_minimum_length() {
        assert_eq!(probe_score(&file(0, 1, 0x900)), PROBE_SCORE);
        assert_eq!(probe_score(&file(0, 1, 0x43)[..0x43]), 0, "shorter than 0x44");
        let mut no_head = file(0, 1, 0x900);
        no_head[0x40] = b'X';
        assert_eq!(probe_score(&no_head), 0, "HEAD missing");
        let mut no_magic = file(0, 1, 0x900);
        no_magic[0] = b'X';
        assert_eq!(probe_score(&no_magic), 0, "MTAF missing");
    }

    #[test]
    fn zero_count_is_refused_and_so_is_a_file_cut_before_the_count() {
        assert!(parse(&file(1_000, 0, 0x900)).is_err());
        assert!(
            parse(&file(1_000, 1, 0x62)[..0x61]).is_err(),
            "cut before byte 0x61: zero count"
        );
    }

    #[test]
    fn duration_is_the_header_value_even_when_large() {
        let header = parse(&file(u32::MAX, 1, 0x900)).expect("header");
        assert_eq!(header.duration, u32::MAX);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
