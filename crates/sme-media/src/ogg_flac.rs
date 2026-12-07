// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005  Matthieu CASTET
// Copyright (c) 2009 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: ported Ogg FLAC mapping header parsing and channel layout table, 2026-10-26, 2026-11-14.
// Derived from: ffmpeg/libavformat/oggparseflac.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/flac.c @ 1041abdc962f

//! Parses the Ogg FLAC mapping header and its embedded STREAMINFO block.

use crate::flac_streaminfo::{FlacStreamInfo, parse as parse_streaminfo};
use crate::malformed::Malformed;

const OGG_FLAC_METADATA_TYPE: u8 = 0x7f;
const STREAMINFO_BYTES: usize = 34;

/// Parsed fields from one Ogg FLAC mapping header packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OggFlacHeader {
    /// Mapping major version (FFmpeg supports version 1).
    pub major_version: u8,
    /// Mapping minor version.
    pub minor_version: u8,
    /// Number of following Ogg packets in the FLAC headers.
    pub header_packets: u16,
    /// FLAC STREAMINFO fields embedded in this mapping header.
    pub streaminfo: FlacStreamInfo,
}

/// Parse a type-127 Ogg FLAC mapping header containing a STREAMINFO block.
pub fn parse(packet: &[u8]) -> Result<OggFlacHeader, Malformed> {
    let metadata_type = packet
        .first()
        .copied()
        .ok_or(Malformed::new(0, "empty Ogg FLAC header"))?
        & 0x7f;
    if metadata_type != OGG_FLAC_METADATA_TYPE {
        return Err(Malformed::new(0, "not an Ogg FLAC mapping header"));
    }
    let mut cursor = 1;
    if take(packet, &mut cursor, 4)? != b"FLAC" {
        return Err(Malformed::new(1, "invalid Ogg FLAC mapping signature"));
    }
    let major_version = *take(packet, &mut cursor, 1)?
        .first()
        .ok_or(Malformed::new(5, "missing Ogg FLAC major version"))?;
    if major_version != 1 {
        return Err(Malformed::new(5, "unsupported Ogg FLAC major version"));
    }
    let minor_version = *take(packet, &mut cursor, 1)?
        .first()
        .ok_or(Malformed::new(6, "missing Ogg FLAC minor version"))?;
    let header_packets_bytes = take(packet, &mut cursor, 2)?;
    let header_packets = u16::from_be_bytes([
        *header_packets_bytes
            .first()
            .ok_or(Malformed::new(7, "truncated Ogg FLAC header count"))?,
        *header_packets_bytes
            .get(1)
            .ok_or(Malformed::new(8, "truncated Ogg FLAC header count"))?,
    ]);
    if take(packet, &mut cursor, 4)? != b"fLaC" {
        return Err(Malformed::new(9, "missing native FLAC marker in Ogg header"));
    }
    let streaminfo_length = read_u32(packet, &mut cursor)?;
    if streaminfo_length != u32::try_from(STREAMINFO_BYTES).unwrap_or(u32::MAX) {
        return Err(Malformed::new(13, "Ogg FLAC STREAMINFO length must be 34 bytes"));
    }
    let streaminfo_bytes = take(packet, &mut cursor, STREAMINFO_BYTES)?;
    let streaminfo = parse_streaminfo(streaminfo_bytes)?;
    if streaminfo.sample_rate == 0 {
        return Err(Malformed::new(23, "invalid Ogg FLAC sample rate"));
    }
    Ok(OggFlacHeader {
        major_version,
        minor_version,
        header_packets,
        streaminfo,
    })
}

/// FFmpeg's default FLAC channel layout names (`flac_channel_layouts`, `libavcodec/flac.c`).
#[must_use]
pub fn channel_layout_name(channels: u8) -> Option<&'static str> {
    Some(match channels {
        1 => "mono",
        2 => "stereo",
        3 => "3.0",
        4 => "quad",
        5 => "5.0(side)",
        6 => "5.1(side)",
        7 => "6.1",
        8 => "7.1",
        _ => return None,
    })
}

fn take<'a>(packet: &'a [u8], cursor: &mut usize, length: usize) -> Result<&'a [u8], Malformed> {
    let end = cursor
        .checked_add(length)
        .ok_or(Malformed::new(*cursor as u64, "Ogg FLAC header offset overflow"))?;
    let bytes = packet
        .get(*cursor..end)
        .ok_or(Malformed::new(packet.len() as u64, "truncated Ogg FLAC mapping header"))?;
    *cursor = end;
    Ok(bytes)
}

fn read_u32(packet: &[u8], cursor: &mut usize) -> Result<u32, Malformed> {
    let bytes = take(packet, cursor, 4)?;
    let raw: [u8; 4] = bytes
        .try_into()
        .map_err(|_| Malformed::new(*cursor as u64, "truncated Ogg FLAC length"))?;
    Ok(u32::from_be_bytes(raw))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::ogg_page::parse_page;

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_flac.ogg");

    fn header_packet() -> &'static [u8] {
        let page = parse_page(FIXTURE).expect("first Ogg FLAC page");
        let length = usize::from(*page.segments.first().expect("header packet segment"));
        page.body.get(..length).expect("complete Ogg FLAC mapping header")
    }

    #[test]
    fn fixture_mapping_header_and_streaminfo_match_ffprobe() {
        let parsed = parse(header_packet()).expect("Ogg FLAC mapping header");
        assert_eq!(
            (parsed.major_version, parsed.minor_version, parsed.header_packets),
            (1, 0, 1)
        );
        assert_eq!(parsed.streaminfo.sample_rate, 8_000);
        assert_eq!(parsed.streaminfo.channels, 1);
        assert_eq!(parsed.streaminfo.bits_per_sample, 16);
        assert_eq!(parsed.streaminfo.total_samples, 0);
    }

    #[test]
    fn rejects_bad_version_magic_and_streaminfo_size() {
        let valid = header_packet();
        for (offset, value) in [(5, 2), (9, b'X'), (16, 33)] {
            let mut changed = valid.to_vec();
            if let Some(byte) = changed.get_mut(offset) {
                *byte = value;
            }
            assert!(parse(&changed).is_err());
        }
        for length in 0..valid.len() {
            assert!(parse(valid.get(..length).unwrap_or_default()).is_err());
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_header_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }

    #[test]
    fn channel_layouts_match_libavcodec_flac() {
        assert_eq!(super::channel_layout_name(1), Some("mono"));
        assert_eq!(super::channel_layout_name(2), Some("stereo"));
        assert_eq!(super::channel_layout_name(3), Some("3.0"));
        assert_eq!(super::channel_layout_name(4), Some("quad"));
        assert_eq!(super::channel_layout_name(5), Some("5.0(side)"));
        assert_eq!(super::channel_layout_name(6), Some("5.1(side)"));
        assert_eq!(super::channel_layout_name(7), Some("6.1"));
        assert_eq!(super::channel_layout_name(8), Some("7.1"));
        assert_eq!(super::channel_layout_name(0), None);
        assert_eq!(super::channel_layout_name(9), None);
    }
}
