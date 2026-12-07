// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Benjamin Larsson
// Copyright (c) Stratos Contributors. Modified: ported the MD STUDIO AEA header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/aeadec.c @ 1041abdc962f

//! The MD STUDIO AEA header: what `aea_read_probe` and `aea_read_header` (`libavformat/aeadec.c`) make of an AEA
//! file, which holds ATRAC1 audio. **Not wired** into `sme probe` yet.
//!
//! The header is a 4-byte magic (`0x800` little-endian, checked by the probe only), a 256-byte title (read up to its
//! first NUL, kept as the `title` tag when non-empty), a 32-bit block count, the channel count at 264, and then the
//! sound units from byte 2048. The stream is ATRAC1 at 44100 Hz with a block align of 212 bytes per channel.
//!
//! The probe needs the input to be longer than 2260 bytes, the magic, a channel byte of 1 or 2 at 264, and the same two
//! bytes at the start of each following sound unit (of 212 bytes per channel). Its score is 25 plus the number of
//! units checked, capped at 100. The score depends on the length of the buffer it is given, as the reader's does; the
//! reference reads zero padding past the end of its buffer, which [`probe_score`] reproduces. So a buffer that ends
//! exactly on a unit boundary scores 0: its last unit is compared with padding.
//!
//! **Differences** from the reader:
//! - The duration and the bit rate are not in the header: `ffprobe` derives them from the packets. The port reports the
//!   channels, rate, block align, title and the declared bit rate (`146000 * channels`) only.
//! - The reader's title read fails on a file shorter than 260 bytes (`ffio_read_size`); the port refuses it.
//! - Channels from 1 to 8 are accepted, as the reader accepts them; the reference's `ffprobe` opens all of them
//!   (measured on 1, 2, 3, 4, 6 and 8).

use crate::malformed::Malformed;

/// The magic the probe checks at 0: `0x800` as a little-endian 32-bit value.
pub const MAGIC: u32 = 0x800;
/// The size of a sound unit per channel (`AT1_SU_SIZE`).
pub const SU_SIZE: usize = 212;
/// The data offset: the sound units start here.
pub const DATA_OFFSET: u64 = 2048;
/// Where the title starts (after the magic).
pub const TITLE_AT: usize = 4;
/// The title's length in bytes (`sizeof(title) - 1`).
pub const TITLE_LEN: usize = 256;
/// Where the block count is.
pub const BLOCK_COUNT_AT: usize = 260;
/// Where the channel count is.
pub const CHANNELS_AT: usize = 264;
/// The sample rate the reader sets.
pub const SAMPLE_RATE: u32 = 44_100;
/// The most channels the reader accepts.
pub const MAX_CHANNELS: u8 = 8;
/// The bit rate the reader declares per channel.
pub const BIT_RATE_PER_CHANNEL: u32 = 146_000;
/// The codec name.
pub const CODEC_NAME: &str = "atrac1";

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AeaHeader {
    /// Channels, 1 to 8.
    pub channels: u32,
    /// Sample rate: 44100.
    pub sample_rate: u32,
    /// Block align: `212 * channels`.
    pub block_align: u32,
    /// The declared bit rate: `146000 * channels` (the packets may give another value; see the module docs).
    pub bit_rate: u64,
    /// The title bytes up to the first NUL, empty when the title is empty.
    pub title: Vec<u8>,
    /// The block count from the header (not checked).
    pub block_count: u32,
    /// Where the sound units start: [`DATA_OFFSET`].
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

/// The probe score: 0 unless the input is longer than `2048 + 212` bytes, the magic is `0x800`, the channel byte is 1 or 2,
/// and every sound unit after the first one repeats the first two bytes of the first one; otherwise 25 plus the number
/// of units checked, capped at 100.
pub fn probe_score(data: &[u8]) -> u8 {
    let size = data.len();
    if size <= DATA_OFFSET as usize + SU_SIZE || le32(data, 0) != MAGIC {
        return 0;
    }
    let channels = read_bytes::<1>(data, CHANNELS_AT)[0];
    if channels != 1 && channels != 2 {
        return 0;
    }
    let block_size = usize::from(channels) * SU_SIZE;
    let mut score: u32 = 0;
    let mut at = DATA_OFFSET as usize + block_size;
    while at + block_size <= size {
        if read_bytes::<2>(data, at) != read_bytes::<2>(data, at + SU_SIZE) {
            return 0;
        }
        score += 1;
        at += block_size;
    }
    u8::try_from((25 + score).min(100)).unwrap_or(100)
}

/// Parses the AEA header.
///
/// # Errors
///
/// [`Malformed`] when the file is shorter than 260 bytes (the title cannot be read), or the channel count is zero or above
/// [`MAX_CHANNELS`].
pub fn parse(data: &[u8]) -> Result<AeaHeader, Malformed> {
    if data.len() < TITLE_AT + TITLE_LEN {
        return Err(Malformed::new(data.len() as u64, "AEA file ends inside the title"));
    }
    let title_bytes = read_bytes::<TITLE_LEN>(data, TITLE_AT);
    let title_end = title_bytes.iter().position(|byte| *byte == 0).unwrap_or(TITLE_LEN);
    let title = title_bytes.get(..title_end).unwrap_or(&[]).to_vec();
    let block_count = le32(data, BLOCK_COUNT_AT);
    let channels = read_bytes::<1>(data, CHANNELS_AT)[0];
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Malformed::new(
            CHANNELS_AT as u64,
            "AEA channel count out of range 1 to 8",
        ));
    }
    let channels_u32 = u32::from(channels);
    Ok(AeaHeader {
        channels: channels_u32,
        sample_rate: SAMPLE_RATE,
        block_align: SU_SIZE as u32 * channels_u32,
        bit_rate: u64::from(BIT_RATE_PER_CHANNEL) * u64::from(channels),
        title,
        block_count,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An AEA header of `len` bytes with the given channels, title and block count.
    fn file(channels: u8, title: &[u8], blocks: u32, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len.max(2048)];
        out[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        out[TITLE_AT..TITLE_AT + title.len().min(TITLE_LEN)].copy_from_slice(&title[..title.len().min(TITLE_LEN)]);
        out[BLOCK_COUNT_AT..BLOCK_COUNT_AT + 4].copy_from_slice(&blocks.to_le_bytes());
        out[CHANNELS_AT] = channels;
        out
    }

    #[test]
    fn mono_header_reads_channels_title_and_block_align() {
        let header = parse(&file(1, b"Track one", 3, 4096)).expect("header");
        assert_eq!(header.channels, 1);
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.block_align, 212);
        assert_eq!(header.bit_rate, 146_000);
        assert_eq!(header.title, b"Track one".to_vec());
        assert_eq!(header.block_count, 3);
        assert_eq!(header.data_offset, 2048);
    }

    #[test]
    fn stereo_block_align_doubles_and_an_empty_title_is_empty() {
        let header = parse(&file(2, b"", 2, 4096)).expect("header");
        assert_eq!(header.block_align, 424);
        assert_eq!(header.bit_rate, 292_000);
        assert!(header.title.is_empty());
    }

    #[test]
    fn a_full_title_keeps_all_256_bytes() {
        let header = parse(&file(2, &[b'A'; 256], 4, 4096)).expect("header");
        assert_eq!(header.title.len(), 256);
    }

    #[test]
    fn channels_outside_one_to_eight_are_refused() {
        assert!(parse(&file(0, b"x", 1, 4096)).is_err(), "zero channels");
        assert!(parse(&file(9, b"x", 1, 4096)).is_err(), "nine channels");
        assert!(parse(&file(8, b"x", 1, 4096)).is_ok(), "eight channels");
    }

    #[test]
    fn a_file_shorter_than_the_title_is_refused() {
        let bytes = file(1, b"x", 1, 4096);
        assert!(parse(&bytes[..259]).is_err(), "259 bytes: the title is cut");
        assert!(
            parse(&bytes[..260]).is_err(),
            "260 bytes: no channel byte, so zero channels"
        );
        assert!(
            parse(&bytes[..265]).is_ok(),
            "265 bytes: the title and the channel byte are there"
        );
    }

    #[test]
    fn probe_needs_the_magic_a_channel_byte_one_or_two_and_matching_units() {
        // Units every 212 bytes from 2048 in a buffer 100 bytes past the third unit: the loop compares the units at
        // 2260 and 2472 with the next ones (both present), and stops before 2684 needs bytes past the end: 25 + 2.
        let len = 2048 + 212 * 3 + 100;
        let mut good = file(1, b"x", 3, len);
        for off in (2048..len).step_by(212) {
            good[off..off + 2].copy_from_slice(&[0x3a, 0x1f]);
        }
        assert_eq!(probe_score(&good), 27);
        let mut bad_unit = good.clone();
        bad_unit[2048 + 212] = 0x99;
        assert_eq!(probe_score(&bad_unit), 0, "a unit's mode bytes differ");
        let mut aligned = file(1, b"x", 3, 2048 + 212 * 3);
        for off in (2048..aligned.len()).step_by(212) {
            aligned[off..off + 2].copy_from_slice(&[0x3a, 0x1f]);
        }
        assert_eq!(
            probe_score(&aligned),
            0,
            "a buffer ending on a unit compares the last unit with padding"
        );
        assert_eq!(
            probe_score(&file(3, b"x", 3, 2048 + 212 * 3 + 100)),
            0,
            "channel byte above 2"
        );
        assert_eq!(
            probe_score(&file(1, b"x", 3, 2048 + 212)),
            0,
            "not longer than 2048 + 212"
        );
        let mut no_magic = good;
        no_magic[1] = 0;
        assert_eq!(probe_score(&no_magic), 0, "magic missing");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
