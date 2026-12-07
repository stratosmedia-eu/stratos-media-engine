// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Ivo van Poorten
// Copyright (c) Stratos Contributors. Modified: ported the Renderware TeXture Dictionary (TXD) reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/txd.c @ 1041abdc962f

//! The Renderware TeXture Dictionary (TXD) stream: what `txd_probe`, `txd_read_header` and `txd_read_packet`
//! (`libavformat/txd.c`) make of a TXD file. **Not wired** into `sme probe` yet.
//!
//! A TXD file is a run of chunks. Each chunk header is 12 bytes, little-endian: an id, a size and a marker. The marker is
//! `0x1803ffff` or `0x1003ffff`; any other ends the stream with an error. The probe needs id `0x16` (a file chunk) at 0 and a
//! marker at 8; its score is 100. The chunks with id `0x16` (file) and `0x15` (texture) are containers: the reader goes on
//! into their contents at once. Id `0x03` (extra) is skipped, and id `0x01` (info) is skipped when its size is 100 or less.
//! A larger info chunk is a packet: its body is the packet. Any other id ends the stream with an error.
//!
//! The stream is `txd` video with a time base of 1/5 and an average frame rate of 5. Its width and height are 0: the parameters
//! come from the bitstream, which the demuxer does not read.
//!
//! **Differences** from the reader:
//! - The packets are listed as (offset, size) pairs; their bodies are not copied. A packet cut short by the end of the file
//!   keeps the bytes that are there, as `av_get_packet` does.
//! - The walk stops at the first error, as the reader's read stops there: the packets before it stand.

/// The file chunk id, which the probe checks at 0: `0x16`.
pub const FILE_ID: u32 = 0x16;
/// The texture container id: `0x15`.
pub const TEXTURE_ID: u32 = 0x15;
/// The extra chunk id, skipped: `0x03`.
pub const EXTRA_ID: u32 = 0x03;
/// The info chunk id: `0x01`.
pub const INFO_ID: u32 = 0x01;
/// The first marker: `0x1803ffff`.
pub const MARKER: u32 = 0x1803_FFFF;
/// The second marker: `0x1003ffff`.
pub const MARKER2: u32 = 0x1003_FFFF;
/// The largest info chunk the reader skips; a larger one is a packet.
pub const INFO_SKIP_MAX: u32 = 100;
/// The chunk header size.
pub const CHUNK_HEADER: usize = 12;

/// One packet: where its body starts and how many bytes it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxdPacket {
    /// The offset of the body in the file.
    pub offset: u64,
    /// The bytes of the body that are in the file (the chunk size, or less at the end of the file).
    pub size: u64,
}

/// The stream as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxdHeader {
    /// The packets, in file order, up to the first error.
    pub packets: Vec<TxdPacket>,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_rl32` returns at end of file.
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

/// Probe score when the file chunk id is at 0 and a marker at 8: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;

/// The probe score as the reader makes it.
pub fn probe_score(data: &[u8]) -> u8 {
    let marker = le32(data, 8);
    if le32(data, 0) == FILE_ID && (marker == MARKER || marker == MARKER2) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Walks the chunks as the reader's packet function does and lists the packets. The header read never fails: a file that
/// holds no chunk has no packets.
pub fn parse(data: &[u8]) -> TxdHeader {
    let len = data.len() as u64;
    let mut pos: u64 = 0;
    let mut packets = Vec::new();
    loop {
        if pos.saturating_add(CHUNK_HEADER as u64) > len {
            break;
        }
        let at = pos as usize;
        let id = le32(data, at);
        let size = le32(data, at + 4);
        let marker = le32(data, at + 8);
        pos += CHUNK_HEADER as u64;
        if marker != MARKER && marker != MARKER2 {
            break;
        }
        match id {
            INFO_ID if size > INFO_SKIP_MAX => {
                let body_left = len.saturating_sub(pos);
                packets.push(TxdPacket {
                    offset: pos,
                    size: u64::from(size).min(body_left),
                });
                pos = pos.saturating_add(u64::from(size));
                if pos > len {
                    break;
                }
            }
            INFO_ID | EXTRA_ID => {
                pos = pos.saturating_add(u64::from(size));
            }
            FILE_ID | TEXTURE_ID => {}
            _ => break,
        }
    }
    TxdHeader { packets }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chunk header with the given id, size and marker, followed by `body`.
    fn chunk(id: u32, marker: u32, size: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&marker.to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn large_info_chunks_are_the_packets_and_containers_are_entered() {
        let bytes = [
            chunk(FILE_ID, MARKER, 0, &[]),
            chunk(TEXTURE_ID, MARKER, 0, &[]),
            chunk(INFO_ID, MARKER, 0x80, &[0x11; 0x80]),
            chunk(INFO_ID, MARKER, 0x90, &[0x22; 0x90]),
        ]
        .concat();
        let header = parse(&bytes);
        assert_eq!(header.packets.len(), 2);
        assert_eq!(
            header.packets[0],
            TxdPacket {
                offset: 12 * 3,
                size: 0x80
            }
        );
        assert_eq!(header.packets[1].size, 0x90);
    }

    #[test]
    fn small_info_and_extra_chunks_are_skipped() {
        let bytes = [
            chunk(FILE_ID, MARKER, 0, &[]),
            chunk(EXTRA_ID, MARKER, 16, &[0; 16]),
            chunk(INFO_ID, MARKER, 50, &[0x33; 50]),
            chunk(INFO_ID, MARKER, 200, &[0x44; 200]),
        ]
        .concat();
        let header = parse(&bytes);
        assert_eq!(header.packets.len(), 1);
        assert_eq!(header.packets[0].size, 200);
    }

    #[test]
    fn a_bad_marker_or_unknown_id_ends_the_walk() {
        let bad_marker = [
            chunk(FILE_ID, MARKER, 0, &[]),
            chunk(INFO_ID, 0x1234_5678, 120, &[0x66; 120]),
        ]
        .concat();
        assert!(parse(&bad_marker).packets.is_empty());
        let unknown = [chunk(FILE_ID, MARKER, 0, &[]), chunk(7, MARKER, 8, &[0x77; 8])].concat();
        assert!(parse(&unknown).packets.is_empty());
    }

    #[test]
    fn a_packet_cut_by_the_end_keeps_what_is_there() {
        let bytes = [chunk(FILE_ID, MARKER, 0, &[]), chunk(INFO_ID, MARKER, 200, &[0x44; 50])].concat();
        let header = parse(&bytes);
        assert_eq!(header.packets, vec![TxdPacket { offset: 24, size: 50 }]);
    }

    #[test]
    fn probe_needs_the_file_id_and_a_marker() {
        assert_eq!(probe_score(&chunk(FILE_ID, MARKER2, 0, &[])), PROBE_SCORE);
        assert_eq!(probe_score(&chunk(INFO_ID, MARKER, 0, &[])), 0, "not a file chunk");
        assert_eq!(probe_score(&chunk(FILE_ID, 0x1234, 0, &[])), 0, "marker not known");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
