// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Martin Storsjo
// Copyright (c) Stratos Contributors. Modified: ported the iLBC storage header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/ilbc.c @ 1041abdc962f

//! The iLBC storage header: what `ilbc_probe` and `ilbc_read_header` (`libavformat/ilbc.c`) make of an iLBC storage
//! file. **Not wired** into `sme probe` yet.
//!
//! The file starts with a 9-byte header: `#!iLBC20\n` (20 ms frames: 38-byte packets, 160 samples, 15200 bit/s) or
//! `#!iLBC30\n` (30 ms frames: 50-byte packets, 240 samples, 13333 bit/s). The stream is mono `ilbc` at 8000 Hz. The
//! probe checks the first six bytes (`#!iLBC`) and scores 100. The packets follow the header; the reader stops at a
//! partial packet, so the duration counts whole packets only.
//!
//! **Differences** from the reader:
//! - A file shorter than nine bytes is refused: the reader's header read fails.
//! - A header other than the two modes is refused, as the reader refuses it.
//! - The packets are not read; the duration is the count of whole packets times the samples per packet, which is what
//!   `ffprobe` reports (measured on 4, 3 (with a partial tail), 0, 1 and 5 packets).

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The first six bytes the probe checks: `#!iLBC`.
pub const PROBE_PREFIX: &[u8; 6] = b"#!iLBC";
/// The header size.
pub const HEADER_LEN: usize = 9;
/// The 20 ms header.
pub const MODE20: &[u8; 9] = b"#!iLBC20\n";
/// The 30 ms header.
pub const MODE30: &[u8; 9] = b"#!iLBC30\n";

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IlbcHeader {
    /// Bytes per packet: 38 (20 ms) or 50 (30 ms).
    pub block_align: u64,
    /// Samples per packet: 160 (20 ms) or 240 (30 ms).
    pub samples_per_packet: u64,
    /// The bit rate the reader declares: 15200 or 13333.
    pub bit_rate: u32,
    /// Whole packets in the file.
    pub packets: u64,
    /// The duration in samples: whole packets times the samples per packet (0 without packets).
    pub duration: u64,
    /// Where the packets start: [`HEADER_LEN`].
    pub data_offset: u64,
}

/// The probe score: [`PROBE_SCORE`] when the input starts with `#!iLBC`; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..6) == Some(&PROBE_PREFIX[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the iLBC header and counts the whole packets.
///
/// # Errors
///
/// [`Malformed`] when the file is shorter than nine bytes or the header is neither mode.
pub fn parse(data: &[u8]) -> Result<IlbcHeader, Malformed> {
    let header = data
        .get(..HEADER_LEN)
        .ok_or_else(|| Malformed::new(data.len() as u64, "iLBC file shorter than its 9-byte header"))?;
    let (block_align, samples_per_packet, bit_rate) = if header == MODE20 {
        (38u64, 160u64, 15_200u32)
    } else if header == MODE30 {
        (50u64, 240u64, 13_333u32)
    } else {
        return Err(Malformed::new(0, "unrecognized iLBC header"));
    };
    let packets = (data.len() as u64 - HEADER_LEN as u64) / block_align;
    Ok(IlbcHeader {
        block_align,
        samples_per_packet,
        bit_rate,
        packets,
        duration: packets * samples_per_packet,
        data_offset: HEADER_LEN as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An iLBC file with the given header and body length.
    fn file(header: &[u8; 9], body: usize) -> Vec<u8> {
        let mut out = header.to_vec();
        out.extend(std::iter::repeat_n(0x55u8, body));
        out
    }

    #[test]
    fn mode_twenty_has_38_byte_packets_and_160_samples() {
        let header = parse(&file(MODE20, 4 * 38)).expect("header");
        assert_eq!(
            (header.block_align, header.samples_per_packet, header.bit_rate),
            (38, 160, 15_200)
        );
        assert_eq!((header.packets, header.duration), (4, 640));
        assert_eq!(header.data_offset, 9);
    }

    #[test]
    fn mode_thirty_has_50_byte_packets_and_240_samples() {
        let header = parse(&file(MODE30, 5 * 50)).expect("header");
        assert_eq!(
            (header.block_align, header.samples_per_packet, header.bit_rate),
            (50, 240, 13_333)
        );
        assert_eq!(header.duration, 1200);
    }

    #[test]
    fn a_partial_packet_is_not_counted() {
        assert_eq!(parse(&file(MODE20, 3 * 38 + 10)).expect("header").packets, 3);
    }

    #[test]
    fn no_packets_gives_zero_duration() {
        assert_eq!(parse(&file(MODE20, 0)).expect("header").duration, 0);
    }

    #[test]
    fn unknown_header_and_a_short_file_are_refused() {
        assert!(parse(&file(b"#!iLBC99\n", 38)).is_err());
        assert!(parse(&file(MODE20, 0)[..8]).is_err(), "eight bytes: the header is cut");
    }

    #[test]
    fn probe_needs_the_prefix() {
        assert_eq!(probe_score(&file(MODE20, 0)), PROBE_SCORE);
        assert_eq!(probe_score(b"#!iLB"), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
