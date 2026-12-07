// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002-2003 Fabrice Bellard
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: MPEG-TS PES timestamp parser, 2026-10-25.
// Derived from: ffmpeg/libavformat/mpegts.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/mpeg.h @ 1041abdc962f

//! MPEG-2 PES header timestamps and data offset for MPEG-TS packets.

use crate::malformed::{Error, Malformed, Result};

/// PES headers carry at most 255 optional bytes after the fixed nine-byte prefix.
const MAX_PES_HEADER_BYTES: usize = 9 + u8::MAX as usize;

/// Parsed PES packet header fields needed by MPEG-TS demuxing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PesHeader {
    /// PES stream identifier.
    pub stream_id: u8,
    /// Packet length field; zero denotes an unbounded PES packet.
    pub packet_length: u16,
    /// Presentation timestamp in the 90 kHz clock, if signalled.
    pub pts: Option<u64>,
    /// Decode timestamp in the 90 kHz clock, if signalled.
    pub dts: Option<u64>,
    /// Byte offset from the PES start to its payload.
    pub header_length: u16,
}

/// Parses a PES header from the beginning of a PES packet.
pub fn parse_pes_header(bytes: &[u8]) -> Result<PesHeader> {
    if bytes.len() < 9 {
        return Err(malformed(bytes.len(), "truncated PES header"));
    }
    if bytes.get(..3) != Some(&[0, 0, 1]) {
        return Err(malformed(0, "invalid PES start code"));
    }
    let stream_id = *bytes.get(3).ok_or_else(|| malformed(3, "missing PES stream id"))?;
    let packet_length = read_u16(bytes, 4)?;
    let flags1 = *bytes.get(6).ok_or_else(|| malformed(6, "missing PES flags"))?;
    if flags1 & 0xc0 != 0x80 {
        return Err(malformed(6, "invalid MPEG-2 PES marker bits"));
    }
    let flags2 = *bytes
        .get(7)
        .ok_or_else(|| malformed(7, "missing PES timestamp flags"))?;
    let optional_len = usize::from(*bytes.get(8).ok_or_else(|| malformed(8, "missing PES header length"))?);
    if packet_length != 0 && usize::from(packet_length) < 3 + optional_len {
        return Err(malformed(4, "PES packet length is shorter than its header"));
    }
    let header_length = 9usize
        .checked_add(optional_len)
        .filter(|length| *length <= MAX_PES_HEADER_BYTES && *length <= bytes.len())
        .ok_or_else(|| malformed(8, "PES optional header exceeds packet data"))?;
    let timestamp_flags = flags2 >> 6;
    if timestamp_flags == 1 {
        return Err(malformed(7, "forbidden PTS/DTS flag combination"));
    }
    let (pts, dts) = match timestamp_flags {
        0 => (None, None),
        2 => {
            if optional_len < 5 {
                return Err(malformed(8, "PES PTS field is truncated"));
            }
            (Some(parse_timestamp(bytes, 9, 0x2)?), None)
        }
        3 => {
            if optional_len < 10 {
                return Err(malformed(8, "PES PTS/DTS fields are truncated"));
            }
            (
                Some(parse_timestamp(bytes, 9, 0x3)?),
                Some(parse_timestamp(bytes, 14, 0x1)?),
            )
        }
        _ => (None, None),
    };
    Ok(PesHeader {
        stream_id,
        packet_length,
        pts,
        dts: if timestamp_flags == 2 { pts } else { dts },
        header_length: u16::try_from(header_length).map_err(|_| malformed(8, "PES header length overflow"))?,
    })
}

fn parse_timestamp(bytes: &[u8], offset: usize, prefix: u8) -> Result<u64> {
    let raw = bytes
        .get(offset..offset.saturating_add(5))
        .ok_or_else(|| malformed(offset, "truncated PES timestamp"))?;
    let first = *raw
        .first()
        .ok_or_else(|| malformed(offset, "truncated PES timestamp"))?;
    let second = *raw
        .get(1)
        .ok_or_else(|| malformed(offset + 1, "truncated PES timestamp"))?;
    let third = *raw
        .get(2)
        .ok_or_else(|| malformed(offset + 2, "truncated PES timestamp"))?;
    let fourth = *raw
        .get(3)
        .ok_or_else(|| malformed(offset + 3, "truncated PES timestamp"))?;
    let fifth = *raw
        .get(4)
        .ok_or_else(|| malformed(offset + 4, "truncated PES timestamp"))?;
    if first >> 4 != prefix || first & 1 == 0 || third & 1 == 0 || fifth & 1 == 0 {
        return Err(malformed(offset, "invalid PES timestamp marker bits"));
    }
    Ok((u64::from((first >> 1) & 7) << 30)
        | (u64::from(u16::from_be_bytes([second, third]) >> 1) << 15)
        | u64::from(u16::from_be_bytes([fourth, fifth]) >> 1))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    bytes
        .get(offset..offset.saturating_add(2))
        .and_then(|part| <[u8; 2]>::try_from(part).ok())
        .map(u16::from_be_bytes)
        .ok_or_else(|| malformed(offset, "truncated PES header"))
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/h264_aac.ts");

    fn first_pes(file: &[u8], pid: u16) -> Option<Vec<u8>> {
        for packet in file.chunks_exact(188) {
            if packet.first().copied()? != 0x47 {
                continue;
            }
            let packet_pid = (u16::from(packet.get(1).copied()? & 0x1f) << 8) | u16::from(*packet.get(2)?);
            if packet_pid != pid || packet.get(1).copied()? & 0x40 == 0 {
                continue;
            }
            let control = packet.get(3).copied()? >> 4 & 3;
            if control == 0 || control == 2 {
                continue;
            }
            let mut offset = 4usize;
            if control == 3 {
                offset = offset.checked_add(usize::from(*packet.get(4)?))?.checked_add(1)?;
            }
            return packet.get(offset..).map(<[u8]>::to_vec);
        }
        None
    }

    #[test]
    fn first_video_and_audio_pts_dts_match_ffprobe() {
        let video = parse_pes_header(&first_pes(FIXTURE, 0x100).expect("first video PES")).expect("video PES header");
        let audio = parse_pes_header(&first_pes(FIXTURE, 0x101).expect("first audio PES")).expect("audio PES header");
        assert_eq!(
            (video.pts, video.dts, video.header_length),
            (Some(137_520), Some(137_520), 14)
        );
        assert_eq!(
            (audio.pts, audio.dts, audio.header_length),
            (Some(126_000), Some(126_000), 14)
        );
    }

    #[test]
    fn malformed_timestamp_and_truncation_are_rejected() {
        assert!(parse_pes_header(&[0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5]).is_err());
        let mut bytes = first_pes(FIXTURE, 0x100).unwrap_or_default();
        bytes.truncate(13);
        assert!(parse_pes_header(&bytes).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_pes_headers_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse_pes_header(&bytes);
        }
    }
}
