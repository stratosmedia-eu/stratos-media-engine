// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007-2008 Vladimir Voroshilov
// Copyright (c) Stratos Contributors. Modified: ported the G.729 BIT demuxer to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/bit.c @ 1041abdc962f

//! The G.729 BIT file: what `probe` and `read_packet` (the demuxer in `libavformat/bit.c`) make of a BIT file.
//! **Not wired** into `sme probe` yet. The muxer in the same file is not ported.
//!
//! A BIT file is a run of records. Each record is a little-endian sync word `0x6b21`, a little-endian size in bits
//! (`0x50` is 80 bits, 10 bytes), and then 16 bits per bit of the frame, each a little-endian word: `0x81` for a one bit,
//! `0x7f` for a zero bit. The stream is mono `g729` at 8000 Hz with a block align of 16. The bits of each record are packed
//! most significant bit first into the packet.
//!
//! **Differences** from the reader:
//! - The sync word is not checked by the reader's packet loop, and it is not checked here either; only the probe reads it.
//! - A record whose size is above 10 bytes ends the packet list (the reader's `MAX_FRAME_SIZE`), and so does a record
//!   cut short. The reader stops there too, so the packets before it stand.
//! - The muxer is not ported.

use crate::malformed::Malformed;

/// The sync word the probe checks: `0x6b21`.
pub const SYNC_WORD: u16 = 0x6b21;
/// The bit value `1`: a word of `0x81`.
pub const BIT_1: u16 = 0x81;
/// The most bytes a packet may have (`MAX_FRAME_SIZE`).
pub const MAX_FRAME_SIZE: usize = 10;
/// The block align the reader sets.
pub const BLOCK_ALIGN: u32 = 16;
/// The sample rate the reader sets.
pub const SAMPLE_RATE: u32 = 8000;

/// The header and packets as the reader makes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitHeader {
    /// Channels: 1.
    pub channels: u32,
    /// Sample rate: 8000.
    pub sample_rate: u32,
    /// Block align: 16.
    pub block_align: u32,
    /// The packets the reader reads, each its unpacked bytes (MSB first).
    pub packets: Vec<Vec<u8>>,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_rl16` returns at end of file.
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

/// The probe score: the reader's record walk over the sync words and sizes; 100 with more than ten valid records, 49
/// with more than two, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let mut i = 0usize;
    let mut valid = 0u32;
    while 2 * i + 3 < data.len() {
        let sync = le16(data, 2 * i);
        i += 1;
        if sync != SYNC_WORD {
            return 0;
        }
        let j = usize::from(le16(data, 2 * i));
        i += 1;
        if j != 0 && !matches!(j, 0x10 | 0x40 | 0x50 | 0x76) {
            return 0;
        }
        if j != 0 {
            valid += 1;
        }
        i += j;
    }
    if valid > 10 {
        100
    } else if valid > 2 {
        49
    } else {
        0
    }
}

/// Parses the BIT file: the fixed stream and the packets, read until a record is cut short or too large.
///
/// # Errors
///
/// [`Malformed`] when the first record is larger than [`MAX_FRAME_SIZE`] bytes or cut short, so the file has no packet.
pub fn parse(data: &[u8]) -> Result<BitHeader, Malformed> {
    let mut packets = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        if pos + 4 > data.len() {
            break;
        }
        let bytes = usize::from(le16(data, pos + 2) / 8);
        if bytes > MAX_FRAME_SIZE {
            break;
        }
        let words_end = pos + 4 + 16 * bytes;
        if words_end > data.len() {
            break;
        }
        let mut payload = vec![0u8; bytes];
        for (j, out) in payload.iter_mut().enumerate() {
            let mut value = 0u8;
            for bit in 0..8 {
                let word_at = pos + 4 + 2 * (8 * j + bit);
                let one = le16(data, word_at) == BIT_1;
                value = (value << 1) | u8::from(one);
            }
            *out = value;
        }
        packets.push(payload);
        pos = words_end;
    }
    if packets.is_empty() && !data.is_empty() {
        return Err(Malformed::new(0, "BIT file has no readable record"));
    }
    Ok(BitHeader {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        block_align: BLOCK_ALIGN,
        packets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One BIT record for a frame of `bytes` bytes: the sync, the size in bits, and 16 bits per bit.
    fn record(frame: &[u8]) -> Vec<u8> {
        let mut out = SYNC_WORD.to_le_bytes().to_vec();
        out.extend_from_slice(&((frame.len() as u16) * 8).to_le_bytes());
        for byte in frame {
            for bit in (0..8).rev() {
                let word: u16 = if (byte >> bit) & 1 == 1 { BIT_1 } else { 0x7F };
                out.extend_from_slice(&word.to_le_bytes());
            }
        }
        out
    }

    #[test]
    fn records_unpack_to_packets_of_their_bytes() {
        let frame = [0x3C, 0x47, 0x52, 0x5D, 0x68, 0x73, 0x7E, 0x89, 0x94, 0x9F];
        let header = parse(&record(&frame)).expect("header");
        assert_eq!(header.channels, 1);
        assert_eq!(header.sample_rate, 8000);
        assert_eq!(header.block_align, 16);
        assert_eq!(header.packets, vec![frame.to_vec()]);
    }

    #[test]
    fn several_records_keep_their_order() {
        let a = [0x11u8; 10];
        let b = [0xEEu8; 10];
        let bytes = [record(&a), record(&b)].concat();
        assert_eq!(parse(&bytes).expect("header").packets, vec![a.to_vec(), b.to_vec()]);
    }

    #[test]
    fn a_record_cut_short_or_too_large_ends_the_list() {
        let frame = [0x55u8; 10];
        let mut bytes = [record(&frame), record(&frame)].concat();
        bytes.truncate(bytes.len() - 3);
        assert_eq!(
            parse(&bytes).expect("header").packets.len(),
            1,
            "the second record is cut"
        );
        let mut large = record(&frame);
        large[2] = 0x58;
        large[3] = 0x00;
        assert!(parse(&large).is_err(), "11 bytes: no packet at all");
    }

    #[test]
    fn an_empty_file_has_no_packets() {
        assert!(parse(&[]).expect("header").packets.is_empty());
    }

    #[test]
    fn probe_needs_valid_records() {
        let frame = [0x33u8; 10];
        let one = record(&frame);
        assert_eq!(probe_score(&one), 0, "one record is not enough");
        let many = [0; 12].iter().flat_map(|_| record(&frame)).collect::<Vec<u8>>();
        assert_eq!(probe_score(&many), 100);
        let mut bad = many.clone();
        bad[0] = 0;
        assert_eq!(probe_score(&bad), 0, "a wrong sync word");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
