// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Michael Tison
// Copyright (c) Stratos Contributors. Modified: ported the CD Graphics (CDG) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/cdg.c @ 1041abdc962f

//! The CD Graphics (CDG) stream: what `read_probe` and `read_header` (`libavformat/cdg.c`) make of a CDG file. **Not
//! wired** into `sme probe` yet.
//!
//! A CDG file has no header: it is a run of 24-byte packets. The probe counts the packets whose first byte, masked with 0x3F,
//! is the command 0x09, and refuses the file when a packet is neither that nor 0. The stream is `cdgraphics` video with a
//! time base of 1/300 (75 sectors a second, 4 packets a sector). The duration is the file size divided by 24, in those units.
//! The decoder sets the picture to 300 by 216; the demuxer does not set it, so the port reports the decoder's size.
//!
//! **Differences** from the reader:
//! - The reference's `ffprobe` 8.1.3 opens a file its probe refuses when the file has the `.cdg` extension (measured on a
//!   file with a foreign packet and on an empty file); the served probe refuses those, so they go to the fallback.
//! - The packets (24 bytes each, the last one possibly short) are not read. The packet count is the file size rounded up to
//!   whole packets, which is what `ffprobe` counts.

use crate::malformed::Malformed;

/// The size of one CDG packet.
pub const PACKET_SIZE: usize = 24;
/// The command the probe counts (masked with [`MASK`]).
pub const COMMAND: u8 = 0x09;
/// The mask the probe applies to the first byte of a packet.
pub const MASK: u8 = 0x3F;
/// The time base denominator: 1/300 seconds.
pub const TIME_BASE_DEN: u32 = 300;
/// The picture width the decoder sets.
pub const WIDTH: u32 = 300;
/// The picture height the decoder sets.
pub const HEIGHT: u32 = 216;

/// The stream as the reader and the decoder make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CdgHeader {
    /// Picture width (set by the decoder: 300).
    pub width: u32,
    /// Picture height (set by the decoder: 216).
    pub height: u32,
    /// Time base denominator: the time base is 1/300.
    pub time_base_den: u32,
    /// The duration in time base units: the file size divided by 24.
    pub duration: u64,
    /// The packets the file holds: its size rounded up to whole packets.
    pub packets: u64,
}

/// The probe score: the number of command packets (100 at most), or 0 when a packet's first byte is neither the command
/// nor zero (only the whole packets within the buffer are checked, as the reader does).
pub fn probe_score(data: &[u8]) -> u8 {
    let count = data.len() / PACKET_SIZE;
    let mut score = 0u32;
    for i in 0..count {
        let first = data.get(i * PACKET_SIZE).copied().unwrap_or(0) & MASK;
        if first == COMMAND {
            score += 1;
        } else if first != 0 {
            return 0;
        }
    }
    u8::try_from(score.min(100)).unwrap_or(100)
}

/// Reads the stream description from the file size.
///
/// # Errors
///
/// [`Malformed`] when the file is empty (the reader's stream has no packets; `ffprobe` shows no duration).
pub fn parse(data: &[u8]) -> Result<CdgHeader, Malformed> {
    if data.is_empty() {
        return Err(Malformed::new(0, "CDG file is empty"));
    }
    let size = data.len() as u64;
    Ok(CdgHeader {
        width: WIDTH,
        height: HEIGHT,
        time_base_den: TIME_BASE_DEN,
        duration: size / PACKET_SIZE as u64,
        packets: size.div_ceil(PACKET_SIZE as u64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A CDG file of `packets` packets whose first bytes are `firsts`, and `tail` extra bytes.
    fn file(firsts: &[u8], tail: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for first in firsts {
            let mut p = vec![0x42u8; PACKET_SIZE];
            p[0] = *first;
            out.extend_from_slice(&p);
        }
        out.extend(std::iter::repeat_n(0x42u8, tail));
        out
    }

    #[test]
    fn duration_is_the_size_over_24_and_packets_round_up() {
        let header = parse(&file(&[COMMAND; 5], 0)).expect("header");
        assert_eq!((header.duration, header.packets), (5, 5));
        let partial = parse(&file(&[COMMAND; 3], 10)).expect("header");
        assert_eq!((partial.duration, partial.packets), (3, 4));
        assert_eq!((header.width, header.height, header.time_base_den), (300, 216, 300));
    }

    #[test]
    fn an_empty_file_is_refused() {
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn probe_counts_commands_and_refuses_foreign_packets() {
        assert_eq!(probe_score(&file(&[COMMAND, 0, COMMAND, 0], 0)), 2);
        assert_eq!(
            probe_score(&file(&[COMMAND, 0x05, COMMAND], 0)),
            0,
            "a foreign first byte"
        );
        let many = file(&[COMMAND; 150], 0);
        assert_eq!(probe_score(&many), 100, "capped at 100");
        assert_eq!(probe_score(&[]), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
