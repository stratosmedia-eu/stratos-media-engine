// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2020 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the CRI HCA header reader to Rust, 2026-11-05.
// Derived from: ffmpeg/libavformat/hca.c @ 1041abdc962f

//! The CRI HCA header: what `hca_probe` and `hca_read_header` (`libavformat/hca.c`) make of an HCA file. **Not
//! wired** into `sme probe` yet. **Header only:** the cipher keys and the decoding are out of scope.
//!
//! The file starts with `HCA` (the high bit of each byte masked off), a version (big-endian), the data offset (big-endian,
//! above 8), then the header up to the data offset. The reader copies that header into a buffer of the data offset plus ten
//! bytes; the last ten bytes hold the three cipher keys, which are the defaults (zero) here. The `fmt` chunk gives the
//! channel count, the 24-bit sample rate and the block count; the `comp` or `dec` chunk gives the block size (at least 8).
//! The duration is `1024 * block count` in 32 bits.
//!
//! **Differences** from the reader: the header is read from a buffer of the same contents, with the key trailer zero; a
//! zero sample rate is refused as [`Error::Unsupported`], since the reader's time base for it is not modelled; the reader's
//! `bytestream2` getters give zero past the end of the buffer and move to its end, which is modelled here.

use crate::malformed::{Error, Malformed};

/// Probe score: `AVPROBE_SCORE_MAX / 3`.
pub const PROBE_SCORE: u8 = 33;
/// The mask the reader applies to every tag and chunk word (`HCA_MASK`).
pub const TAG_MASK: u32 = 0x7f7f_7f7f;
/// `MKTAG('H', 'C', 'A', 0)`.
pub const HCA_TAG: u32 = u32::from_le_bytes(*b"HCA\0");
/// `MKTAG('f', 'm', 't', 0)`.
pub const FMT_TAG: u32 = u32::from_le_bytes(*b"fmt\0");
/// `MKTAG('c', 'o', 'm', 'p')`.
pub const COMP_TAG: u32 = u32::from_le_bytes(*b"comp");
/// `MKTAG('d', 'e', 'c', 0)`.
pub const DEC_TAG: u32 = u32::from_le_bytes(*b"dec\0");
/// Samples per HCA block (`1024 * block_count` is the duration).
pub const SAMPLES_PER_BLOCK: u32 = 1024;
/// The smallest block size the reader accepts.
pub const MIN_BLOCK_SIZE: u16 = 8;
/// Bytes of the header before the copied part: the tag and the version and data offset words.
pub const COPY_START: usize = 8;
/// Bytes of key trailer the reader appends after the data offset (`extradata_size - 10`).
pub const KEY_TRAILER_BYTES: usize = 10;

/// The stream the reader declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HcaHeader {
    /// The version word.
    pub version: u16,
    /// Where the audio starts: the data offset (`hca_read_header` seeks there).
    pub data_offset: u16,
    /// Channels, as the byte holds them (the reader does not check a zero count).
    pub channels: u8,
    /// Sample rate in Hz, the 24-bit value of the `fmt` chunk.
    pub sample_rate: u32,
    /// Block count from the `fmt` chunk.
    pub block_count: u32,
    /// Block size from the `comp` or `dec` chunk, at least [`MIN_BLOCK_SIZE`]; the packet size.
    pub block_size: u16,
    /// The duration in samples: `1024 * block_count` in 32 bits, which wraps (the reader's `uint32_t`).
    pub duration: u32,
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

/// The probe score: [`PROBE_SCORE`] when the first word masked is `HCA\0` and the word at 8 masked is `fmt\0`; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let first = u32::from_le_bytes(read_bytes::<4>(data, 0)) & TAG_MASK;
    let second = u32::from_le_bytes(read_bytes::<4>(data, 8)) & TAG_MASK;
    if first == HCA_TAG && second == FMT_TAG {
        PROBE_SCORE
    } else {
        0
    }
}

/// A read cursor over the header buffer with `bytestream2` semantics: a read that does not fit returns zero and moves the
/// cursor to the end, so every later read is zero too.
struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Cursor<'_> {
    /// Takes `N` bytes, or zero and the end of the buffer when fewer are left.
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let left = self.bytes.len().saturating_sub(self.pos);
        if left < N {
            self.pos = self.bytes.len();
            return [0u8; N];
        }
        let out = read_bytes::<N>(self.bytes, self.pos);
        self.pos += N;
        out
    }

    fn le32(&mut self) -> u32 {
        u32::from_le_bytes(self.take::<4>())
    }

    fn be32(&mut self) -> u32 {
        u32::from_be_bytes(self.take::<4>())
    }

    fn be16(&mut self) -> u16 {
        u16::from_be_bytes(self.take::<2>())
    }

    fn be24(&mut self) -> u32 {
        let [a, b, c] = self.take::<3>();
        u32::from_be_bytes([0, a, b, c])
    }

    fn byte(&mut self) -> u8 {
        self.take::<1>()[0]
    }

    fn skip(&mut self, count: usize) {
        self.pos = self.pos.saturating_add(count).min(self.bytes.len());
    }
}

/// Parses the HCA header.
///
/// # Errors
///
/// [`Malformed`] when the data offset is 8 or less, the file is shorter than the data offset, the `fmt` tag is missing, the
/// chunk after the block count is neither `comp` nor `dec`, or the block size is below 8. [`Error::Unsupported`] for a zero
/// sample rate.
pub fn parse(data: &[u8]) -> Result<HcaHeader, Error> {
    let version = u16::from_be_bytes(read_bytes::<2>(data, 4));
    let data_offset = u16::from_be_bytes(read_bytes::<2>(data, 6));
    if data_offset <= 8 {
        return Err(Malformed::new(6, "HCA data offset of 8 or less").into());
    }
    let offset = usize::from(data_offset);
    // The reader reads `data_offset - 8` bytes from offset 8: a short read is an error.
    let header = data
        .get(COPY_START..offset)
        .ok_or_else(|| Malformed::new(COPY_START as u64, "HCA header cut short"))?;
    // The buffer is `data_offset + 10` bytes: the copied header, then the key trailer (zero: the default keys).
    let mut buffer = vec![0u8; offset + KEY_TRAILER_BYTES];
    for (dst, src) in buffer.iter_mut().skip(COPY_START).zip(header) {
        *dst = *src;
    }
    let mut cursor = Cursor {
        bytes: buffer.get(COPY_START..).unwrap_or(&[]),
        pos: 0,
    };
    if cursor.le32() & TAG_MASK != FMT_TAG {
        return Err(Malformed::new(COPY_START as u64, "HCA fmt tag missing").into());
    }
    let channels = cursor.byte();
    let sample_rate = cursor.be24();
    let block_count = cursor.be32();
    cursor.skip(4);
    let chunk = cursor.le32() & TAG_MASK;
    if chunk != COMP_TAG && chunk != DEC_TAG {
        return Err(Malformed::new(COPY_START as u64, "HCA comp or dec chunk missing").into());
    }
    let block_size = cursor.be16();
    if block_size < MIN_BLOCK_SIZE {
        return Err(Malformed::new(COPY_START as u64, "HCA block size below 8").into());
    }
    if sample_rate == 0 {
        return Err(Error::Unsupported("HCA sample rate zero"));
    }
    Ok(HcaHeader {
        version,
        data_offset,
        channels,
        sample_rate,
        block_count,
        block_size,
        duration: block_count.wrapping_mul(SAMPLES_PER_BLOCK),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header of `data_offset` bytes: `HCA\0`, version 0x0200, the data offset, `fmt\0`, channels, a 24-bit rate, the block
    /// count, four bytes, `comp` and the block size; the rest is zero, then `audio` after the data offset.
    fn file(data_offset: u16, channels: u8, rate: u32, blocks: u32, block_size: u16, audio: &[u8]) -> Vec<u8> {
        let mut out = b"HCA\0".to_vec();
        out.extend_from_slice(&0x0200u16.to_be_bytes());
        out.extend_from_slice(&data_offset.to_be_bytes());
        out.extend_from_slice(b"fmt\0");
        out.push(channels);
        out.extend_from_slice(&rate.to_be_bytes()[1..]);
        out.extend_from_slice(&blocks.to_be_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(b"comp");
        out.extend_from_slice(&block_size.to_be_bytes());
        out.resize(usize::from(data_offset), 0);
        out.extend_from_slice(audio);
        out
    }

    #[test]
    fn header_reads_channels_rate_blocks_and_block_size() {
        let bytes = file(0x40, 2, 48_000, 10, 0x0100, &[9; 16]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.version, 0x0200);
        assert_eq!(header.data_offset, 0x40);
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 48_000);
        assert_eq!(header.block_count, 10);
        assert_eq!(header.block_size, 0x100);
        assert_eq!(header.duration, 10 * 1024);
    }

    #[test]
    fn duration_wraps_like_the_reader_word() {
        let header = parse(&file(0x40, 1, 8_000, 0x0040_0000, 0x100, &[])).expect("header");
        assert_eq!(header.duration, 0, "1024 * 0x400000 is 2^32 and wraps to zero");
    }

    #[test]
    fn probe_needs_the_masked_tags() {
        assert_eq!(probe_score(&file(0x40, 2, 48_000, 1, 0x100, &[])), PROBE_SCORE);
        let mut high_bit = file(0x40, 2, 48_000, 1, 0x100, &[]);
        high_bit[3] = 0x80;
        assert_eq!(
            probe_score(&high_bit),
            PROBE_SCORE,
            "the high bit of a tag byte is masked off"
        );
        let mut no_fmt = file(0x40, 2, 48_000, 1, 0x100, &[]);
        no_fmt[8] = b'X';
        assert_eq!(probe_score(&no_fmt), 0);
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(8, 2, 48_000, 1, 0x100, &[])).is_err(), "data offset 8");
        let mut no_fmt = file(0x40, 2, 48_000, 1, 0x100, &[]);
        no_fmt[8] = b'X';
        assert!(parse(&no_fmt).is_err(), "fmt tag");
        let mut no_comp = file(0x40, 2, 48_000, 1, 0x100, &[]);
        no_comp[24] = b'x';
        assert!(parse(&no_comp).is_err(), "comp or dec chunk");
        assert!(parse(&file(0x40, 2, 48_000, 1, 7, &[])).is_err(), "block size 7");
        assert!(parse(&file(0x40, 2, 0, 1, 0x100, &[])).is_err(), "rate zero");
        let short = file(0x40, 2, 48_000, 1, 0x100, &[]);
        assert!(parse(&short[..0x30]).is_err(), "header cut short");
    }

    #[test]
    fn a_zero_channel_count_is_read_as_the_reader_does() {
        let header = parse(&file(0x40, 0, 48_000, 1, 0x100, &[])).expect("header");
        assert_eq!(header.channels, 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
