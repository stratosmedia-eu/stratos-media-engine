// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2017 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the MIDI Sample Dump Standard (SDS) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/sdsdec.c @ 1041abdc962f

//! The MIDI Sample Dump Standard (SDS) header: what `sds_probe` and `sds_read_header` (`libavformat/sdsdec.c`) make
//! of an SDS file, which holds mono samples of 8 to 28 bits in 32-bit words. **Not wired** into `sme probe` yet.
//!
//! The probe needs the big-endian value `0xF07E0001` at 0, `0xF7` at 20 and a bit depth of 8 to 28 at 6; its score is
//! `AVPROBE_SCORE_EXTENSION` (50). The header is 21 bytes: the bit depth at 6, the sample period as 24 little-endian bits at
//! 7 (decoded by dropping the top bit of each byte: `(x & 0x7F) | ((x & 0x7F00) >> 1) | ((x & 0x7F0000) >> 2)`). The rate is
//! `1000000000 / period`, or 16000 when the period is zero. The packets are 127 bytes each and carry 240 bytes of samples
//! (bit depth below 14), 160 (below 21) or 120 (otherwise) per packet, so the duration is
//! `((size - 21) / 127) * block size / 4` samples. The codec is `pcm_u32le`, mono.
//!
//! **Differences** from the reader:
//! - A rate of zero is refused: a period above 10^9 gives a zero rate, which the reference's `ffprobe` 8.1.3 fails on
//!   ("Invalid sample rate" is the reader's refusal; the reference's own failure on zero is taken as the rule).
//! - A bit depth outside 8 to 28 is refused, as the reader refuses it; the reference fails on 7 and 29 (measured).
//! - The packets are not read; the duration counts them from the size, as the reader does.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_EXTENSION`.
pub const PROBE_SCORE: u8 = 50;
/// The big-endian value at 0: `0xF07E0001`.
pub const MAGIC: u32 = 0xF07E_0001;
/// The header size: the first packet starts here (`avio_skip(pb, 11)` after the 10 fields).
pub const HEADER_LEN: u64 = 21;
/// The size of one packet in bytes.
pub const PACKET_LEN: u64 = 127;
/// The rate when the period is zero.
pub const DEFAULT_RATE: u32 = 16_000;

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdsHeader {
    /// Bits per sample: 8 to 28.
    pub bit_depth: u32,
    /// Samples per packet: 240, 160 or 120 (`s->size`).
    pub block_size: u32,
    /// Sample rate in Hz: `1000000000 / period`, or 16000 for a zero period.
    pub sample_rate: u32,
    /// Packets in the file: `(size - 21) / 127`.
    pub packets: u64,
    /// The duration in samples: `packets * block_size / 4`.
    pub duration: u64,
    /// Where the first packet starts: [`HEADER_LEN`].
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

/// The SDS period decode: the top bit of each byte of the 24-bit value is dropped.
pub fn decode_period(raw: u32) -> u32 {
    (raw & 0x7F) | ((raw & 0x7F00) >> 1) | ((raw & 0x7F_0000) >> 2)
}

/// The probe score: [`PROBE_SCORE`] when the value at 0 is [`MAGIC`], byte 20 is `0xF7` and byte 6 is 8 to 28; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let magic = u32::from_be_bytes(read_bytes::<4>(data, 0));
    let depth = read_bytes::<1>(data, 6)[0];
    if magic == MAGIC && read_bytes::<1>(data, 20)[0] == 0xF7 && (8..=28).contains(&depth) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the SDS header.
///
/// # Errors
///
/// [`Malformed`] when the bit depth is outside 8 to 28 or the rate comes out as zero.
pub fn parse(data: &[u8]) -> Result<SdsHeader, Malformed> {
    let depth = read_bytes::<1>(data, 6)[0];
    if !(8..=28).contains(&depth) {
        return Err(Malformed::new(6, "SDS bit depth outside 8 to 28"));
    }
    let raw = {
        let [a, b, c] = read_bytes::<3>(data, 7);
        u32::from_le_bytes([a, b, c, 0])
    };
    let period = decode_period(raw);
    let sample_rate = 1_000_000_000u32.checked_div(period).unwrap_or(DEFAULT_RATE);
    if sample_rate == 0 {
        return Err(Malformed::new(7, "SDS sample rate is zero"));
    }
    let block_size = if depth < 14 {
        240
    } else if depth < 21 {
        160
    } else {
        120
    };
    let size = data.len() as u64;
    let packets = size.saturating_sub(HEADER_LEN) / PACKET_LEN;
    Ok(SdsHeader {
        bit_depth: u32::from(depth),
        block_size,
        sample_rate,
        packets,
        duration: packets * u64::from(block_size) / 4,
        data_offset: HEADER_LEN,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The raw 24-bit value that decodes to `period` (the inverse of [`decode_period`] for periods below 2^21).
    fn encode_period(period: u32) -> u32 {
        (period & 0x7F) | (((period >> 7) & 0x7F) << 8) | (((period >> 14) & 0x7F) << 16)
    }

    /// An SDS header of 21 bytes with the given bit depth and raw period, plus `packets` packets.
    fn file(depth: u8, raw_period: u32, packets: usize) -> Vec<u8> {
        let mut out = vec![0u8; 21 + 127 * packets];
        out[0..4].copy_from_slice(&MAGIC.to_be_bytes());
        out[6] = depth;
        out[7..10].copy_from_slice(&raw_period.to_le_bytes()[..3]);
        out[20] = 0xF7;
        out
    }

    #[test]
    fn decode_drops_the_top_bit_of_each_byte() {
        assert_eq!(decode_period(0x0000_0001), 1);
        assert_eq!(
            decode_period(0x0000_0080),
            0,
            "the top bit of the first byte is dropped"
        );
        assert_eq!(decode_period(0x0001_0000), 0x4000, "bit 16 moves down two places");
    }

    #[test]
    fn rate_follows_the_period_and_zero_gives_16000() {
        assert_eq!(parse(&file(16, 0, 3)).expect("header").sample_rate, 16_000);
        let raw = encode_period(22_675);
        assert_eq!(parse(&file(16, raw, 3)).expect("header").sample_rate, 44_101);
    }

    #[test]
    fn block_size_and_duration_follow_the_bit_depth() {
        let eight = parse(&file(8, 0, 3)).expect("8 bits");
        assert_eq!((eight.block_size, eight.duration), (240, 3 * 240 / 4));
        let sixteen = parse(&file(16, 0, 3)).expect("16 bits");
        assert_eq!((sixteen.block_size, sixteen.duration), (160, 3 * 160 / 4));
        let twentyfour = parse(&file(24, 0, 3)).expect("24 bits");
        assert_eq!((twentyfour.block_size, twentyfour.duration), (120, 3 * 120 / 4));
    }

    #[test]
    fn bit_depth_outside_eight_to_twenty_eight_is_refused() {
        assert!(parse(&file(7, 0, 3)).is_err());
        assert!(parse(&file(29, 0, 3)).is_err());
        assert!(parse(&file(28, 0, 3)).is_ok());
    }

    #[test]
    fn a_short_file_has_no_packets_and_a_zero_duration() {
        let header = parse(&file(16, 0, 0)).expect("header");
        assert_eq!((header.packets, header.duration), (0, 0));
    }

    #[test]
    fn probe_needs_the_magic_the_tail_byte_and_a_depth() {
        assert_eq!(probe_score(&file(16, 0, 3)), PROBE_SCORE);
        let mut no_tail = file(16, 0, 3);
        no_tail[20] = 0;
        assert_eq!(probe_score(&no_tail), 0);
        assert_eq!(probe_score(&file(7, 0, 3)), 0, "depth 7");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
