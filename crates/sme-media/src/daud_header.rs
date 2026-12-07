// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005 Reimar Döffinger
// Copyright (c) Stratos Contributors. Modified: ported the D-Cinema audio stream declaration and packet reader to Rust (H266), 2026-11-01.
// Derived from: ffmpeg/libavformat/dauddec.c @ 1041abdc962f

//! The D-Cinema audio stream and packets (H266): what `daud_header` and `daud_packet` (`libavformat/dauddec.c`) make of a
//! `.302` or `.daud` file. **Not wired** into `sme probe` yet.
//!
//! A D-Cinema audio file has no header and no magic, so there is no probe score. It is a sequence of packets: a 2-byte
//! big-endian size, 2 unknown bytes, then the payload. The stream is fixed: `pcm_s24daud`, six channels in the 5.1(side)
//! layout, 96 kHz, block align 18, bit rate 13,824,000, time base 1/96000.
//!
//! Differences to the reader: [`next_packet`] never fails. A payload cut by the end of the file is returned shorter with
//! `corrupt` set, as `av_get_packet` flags it. A trailing packet header of fewer than four bytes ends the stream: the reader
//! reads it as zeros, and the reference ffprobe prints no packet for two trailing bytes.

/// Bytes in a packet header: the big-endian size and two unknown bytes (`daud_packet`).
pub const PACKET_HEADER_SIZE: usize = 4;
/// Sample rate in Hz; also the denominator of the time base (`avpriv_set_pts_info(st, 64, 1, 96000)`).
pub const SAMPLE_RATE: u32 = 96_000;
/// Channels: the D-Cinema muxer requires six.
pub const CHANNELS: u32 = 6;
/// Channel mask of `AV_CHANNEL_LAYOUT_5POINT1` (FL, FR, FC, LFE, SL, SR): the 5.1(side) layout.
pub const CHANNEL_MASK: u32 = 0x60f;
/// Bits per sample of `pcm_s24daud`.
pub const BITS_PER_SAMPLE: u32 = 24;
/// Block align: one frame of six 3-byte samples.
pub const BLOCK_ALIGN: u32 = 18;
/// Bit rate: `3 * 6 * 96000 * 8`.
pub const BIT_RATE: u64 = 3 * 6 * 96_000 * 8;

/// The stream the reader declares (`daud_header`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DaudStream {
    /// Codec name, `pcm_s24daud`.
    pub codec_name: &'static str,
    /// Channels: [`CHANNELS`].
    pub channels: u32,
    /// Channel mask: [`CHANNEL_MASK`].
    pub channel_mask: u32,
    /// Sample rate in Hz: [`SAMPLE_RATE`].
    pub sample_rate: u32,
    /// Bits per coded sample: [`BITS_PER_SAMPLE`].
    pub bits_per_coded_sample: u32,
    /// Block align: [`BLOCK_ALIGN`].
    pub block_align: u32,
    /// Bit rate: [`BIT_RATE`].
    pub bit_rate: u64,
}

/// The stream declaration of the reader. Nothing is read from the file.
pub const fn stream() -> DaudStream {
    DaudStream {
        codec_name: "pcm_s24daud",
        channels: CHANNELS,
        channel_mask: CHANNEL_MASK,
        sample_rate: SAMPLE_RATE,
        bits_per_coded_sample: BITS_PER_SAMPLE,
        block_align: BLOCK_ALIGN,
        bit_rate: BIT_RATE,
    }
}

/// One packet of a D-Cinema audio file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DaudPacket<'a> {
    /// The size the packet header declares.
    pub declared_size: u16,
    /// The payload the file holds: `declared_size` bytes, or fewer when the file ends first.
    pub payload: &'a [u8],
    /// True when the file ends before the declared size (`AV_PKT_FLAG_CORRUPT`).
    pub corrupt: bool,
}

/// Reads the packet at the start of `data`.
///
/// Returns the packet and the number of bytes it takes (its header and the payload it holds), so a caller advances by that
/// count. Returns `None` at the end of the file, including a trailing header shorter than [`PACKET_HEADER_SIZE`] bytes.
pub fn next_packet(data: &[u8]) -> Option<(DaudPacket<'_>, usize)> {
    let (header, rest) = data.split_first_chunk::<PACKET_HEADER_SIZE>()?;
    let declared_size = u16::from_be_bytes([header[0], header[1]]);
    let take = usize::from(declared_size).min(rest.len());
    let payload = rest.get(..take)?;
    let packet = DaudPacket {
        declared_size,
        payload,
        corrupt: take < usize::from(declared_size),
    };
    Some((packet, PACKET_HEADER_SIZE + take))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet with the given declared size and payload bytes (the unknown two bytes are zero).
    fn packet(declared_size: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = declared_size.to_be_bytes().to_vec();
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn stream_matches_the_reference() {
        // ffprobe on a reference-written file: pcm_s24daud, channels=6, channel_layout=5.1(side), sample_rate=96000,
        // time_base=1/96000, bit_rate=13824000
        let stream = stream();
        assert_eq!(stream.codec_name, "pcm_s24daud");
        assert_eq!(stream.channels, 6);
        assert_eq!(stream.channel_mask, 0x60f);
        assert_eq!(stream.sample_rate, 96_000);
        assert_eq!(stream.bit_rate, 13_824_000);
        assert_eq!(stream.block_align, 18);
        assert_eq!(stream.bits_per_coded_sample, 24);
    }

    #[test]
    fn full_packet_takes_its_header_and_payload() {
        let bytes = packet(3, &[1, 2, 3]);
        let (parsed, used) = next_packet(&bytes).unwrap();
        assert_eq!(parsed.declared_size, 3);
        assert_eq!(parsed.payload, &[1, 2, 3]);
        assert!(!parsed.corrupt);
        assert_eq!(used, 7);
    }

    #[test]
    fn short_payload_is_returned_corrupt_as_the_reader_flags_it() {
        // The reference, on a file whose last packet declares 100 bytes and holds 10: packet,10,34568,K_C
        let bytes = packet(100, &[7; 10]);
        let (parsed, used) = next_packet(&bytes).unwrap();
        assert_eq!(parsed.declared_size, 100);
        assert_eq!(parsed.payload.len(), 10);
        assert!(parsed.corrupt);
        assert_eq!(used, 14);
    }

    #[test]
    fn zero_size_packet_is_empty_and_takes_four_bytes() {
        let bytes = packet(0, &[]);
        let (parsed, used) = next_packet(&bytes).unwrap();
        assert!(parsed.payload.is_empty());
        assert!(!parsed.corrupt);
        assert_eq!(used, PACKET_HEADER_SIZE);
    }

    #[test]
    fn trailing_partial_header_ends_the_stream() {
        assert!(next_packet(&[]).is_none());
        assert!(next_packet(&[0, 16]).is_none());
        assert!(next_packet(&[0, 16, 0]).is_none());
    }

    #[test]
    fn packets_walk_to_the_end() {
        let mut bytes = packet(2, &[1, 1]);
        bytes.extend(packet(1, &[9]));
        let mut rest = bytes.as_slice();
        let mut count = 0;
        while let Some((_, used)) = next_packet(rest) {
            rest = &rest[used..];
            count += 1;
        }
        assert_eq!(count, 2);
        assert!(rest.is_empty());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_walk_to_the_end(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let mut rest = bytes.as_slice();
            while let Some((parsed, used)) = next_packet(rest) {
                assert!(used >= PACKET_HEADER_SIZE && used <= rest.len());
                assert!(parsed.payload.len() <= usize::from(parsed.declared_size));
                rest = &rest[used..];
            }
        }
    }
}
