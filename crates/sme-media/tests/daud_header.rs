// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The D-Cinema audio packets against the pinned reference ffprobe 8.1.3-1 on files its muxer wrote (`ffmpeg -f daud`, H266).
//! The goldens are the `ffprobe -show_packets` lines: `packet,<size>,<pos>,<flags>`, where `K_C` marks a corrupt packet.

use sme_media::daud_header::{CHANNEL_MASK, next_packet, stream};

/// Walks the packets of `bytes` as `(declared size, payload length, corrupt, payload offset)`.
fn packets(bytes: &[u8]) -> Vec<(u16, usize, bool, usize)> {
    let mut out = Vec::new();
    let mut offset = 0;
    while let Some((parsed, used)) = next_packet(&bytes[offset..]) {
        out.push((parsed.declared_size, parsed.payload.len(), parsed.corrupt, offset + 4));
        offset += used;
    }
    out
}

#[test]
fn reference_file_has_one_full_packet() {
    // ffprobe: packet,34560,4,K__ (the file is 34564 bytes: a 4-byte header and 34560 payload bytes)
    let bytes = include_bytes!("fixtures/daud/ref_6ch_96k.daud");
    assert_eq!(bytes.len(), 34564);
    assert_eq!(packets(bytes), vec![(34560, 34560, false, 4)]);
}

#[test]
fn short_last_packet_is_corrupt_at_the_reference_position() {
    // ffprobe: packet,34560,4,K__ then packet,10,34568,K_C (declared 100, 10 bytes in the file)
    let bytes = include_bytes!("fixtures/daud/short_last_packet.daud");
    assert_eq!(packets(bytes), vec![(34560, 34560, false, 4), (100, 10, true, 34568)]);
}

#[test]
fn stream_declaration_matches_the_reference_probe() {
    // ffprobe on the reference file: channels=6, channel_layout=5.1(side), sample_rate=96000, bit_rate=13824000
    let stream = stream();
    assert_eq!(stream.channels, 6);
    assert_eq!(stream.channel_mask, CHANNEL_MASK);
    assert_eq!(stream.sample_rate, 96_000);
    assert_eq!(stream.bit_rate, 13_824_000);
}
