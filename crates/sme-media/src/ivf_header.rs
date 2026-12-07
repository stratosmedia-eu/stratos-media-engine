// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2010 David Conrad
// Copyright (c) 2000 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported IVF stream fields and probe, 2026-10-30.
// Derived from: ffmpeg/libavformat/ivfdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/riff.c @ 1041abdc962f

//! IVF video stream header fields for VP8, VP9 and AV1.

use crate::malformed::Malformed;

const HEADER_SIZE: usize = 32;

/// Stream fields selected by FFmpeg's IVF `read_header`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IvfHeader {
    /// Codec ID resolved from the little-endian `VP80`, `VP90` or `AV01` tag.
    pub codec_name: &'static str,
    /// Four-byte IVF codec tag.
    pub codec_tag: &'static str,
    /// Coded width from the IVF header.
    pub width: u16,
    /// Coded height from the IVF header.
    pub height: u16,
    /// PTS time-base numerator, stored after the denominator in the IVF header.
    pub time_base_num: u32,
    /// PTS time-base denominator.
    pub time_base_den: u32,
    /// Number of frames declared by the container; FFmpeg also uses this as stream duration.
    pub frame_count: u32,
    /// First frame record offset after the fixed-size IVF header.
    pub data_offset: u64,
}

/// FFmpeg's IVF probe: `DKIF`, version zero and a 32-byte header size.
pub fn probe(data: &[u8]) -> bool {
    data.len() >= 8 && data.get(..4) == Some(b"DKIF") && read_u16(data, 4) == Some(0) && read_u16(data, 6) == Some(32)
}

/// Parse the fixed IVF header and the codec tags used for VP8, VP9 and AV1.
pub fn parse(data: &[u8]) -> Result<IvfHeader, Malformed> {
    if !probe(data) {
        return Err(Malformed::new(0, "invalid IVF probe header"));
    }
    if data.len() < HEADER_SIZE {
        return Err(Malformed::new(
            u64::try_from(data.len()).unwrap_or(u64::MAX),
            "truncated IVF stream header",
        ));
    }
    let tag: [u8; 4] = data
        .get(8..12)
        .ok_or_else(|| Malformed::new(8, "truncated IVF codec tag"))?
        .try_into()
        .map_err(|_| Malformed::new(8, "invalid IVF codec tag"))?;
    let (codec_name, codec_tag) = match &tag {
        b"VP80" => ("vp8", "VP80"),
        b"VP90" => ("vp9", "VP90"),
        b"AV01" => ("av1", "AV01"),
        _ => return Err(Malformed::new(8, "unsupported IVF codec tag")),
    };
    let width = read_u16(data, 12).ok_or_else(|| Malformed::new(12, "truncated IVF width"))?;
    let height = read_u16(data, 14).ok_or_else(|| Malformed::new(14, "truncated IVF height"))?;
    let time_base_den = read_u32(data, 16).ok_or_else(|| Malformed::new(16, "truncated IVF time-base denominator"))?;
    let time_base_num = read_u32(data, 20).ok_or_else(|| Malformed::new(20, "truncated IVF time-base numerator"))?;
    let frame_count = read_u32(data, 24).ok_or_else(|| Malformed::new(24, "truncated IVF frame count"))?;
    if time_base_den == 0 || time_base_num == 0 {
        return Err(Malformed::new(16, "IVF time base is zero"));
    }
    Ok(IvfHeader {
        codec_name,
        codec_tag,
        width,
        height,
        time_base_num,
        time_base_den,
        frame_count,
        data_offset: u64::try_from(HEADER_SIZE).unwrap_or(u64::MAX),
    })
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    Some(u16::from_le_bytes(data.get(offset..end)?.try_into().ok()?))
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    Some(u32::from_le_bytes(data.get(offset..end)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP8: &[u8] = include_bytes!("../tests/fixtures/ivf/vp8_64.ivf");
    const VP9: &[u8] = include_bytes!("../tests/fixtures/ivf/vp9_64.ivf");
    const AV1: &[u8] = include_bytes!("../tests/fixtures/ivf/av1_64.ivf");

    fn header(tag: &[u8; 4]) -> Vec<u8> {
        let mut data = Vec::from(&b"DKIF\0\0\x20\0"[..]);
        data.extend_from_slice(tag);
        data.extend_from_slice(&32_u16.to_le_bytes());
        data.extend_from_slice(&24_u16.to_le_bytes());
        data.extend_from_slice(&25_u32.to_le_bytes());
        data.extend_from_slice(&1_u32.to_le_bytes());
        data.extend_from_slice(&3_u32.to_le_bytes());
        data.extend_from_slice(&0_u32.to_le_bytes());
        data
    }

    #[test]
    fn probe_and_fields_match_all_supported_tags() {
        for (tag, codec) in [(b"VP80", "vp8"), (b"VP90", "vp9"), (b"AV01", "av1")] {
            let bytes = header(tag);
            assert!(probe(&bytes[..8]));
            let parsed = parse(&bytes).expect("valid IVF header");
            assert_eq!(
                (parsed.codec_name, parsed.codec_tag),
                (codec, std::str::from_utf8(tag).expect("ASCII tag"))
            );
            assert_eq!((parsed.width, parsed.height), (32, 24));
            assert_eq!(
                (
                    parsed.time_base_num,
                    parsed.time_base_den,
                    parsed.frame_count,
                    parsed.data_offset
                ),
                (1, 25, 3, 32)
            );
        }
    }

    #[test]
    fn reference_stream_fields_match_ffprobe() {
        for (data, codec) in [(VP8, "vp8"), (VP9, "vp9"), (AV1, "av1")] {
            let parsed = parse(data).expect("reference IVF file");
            assert_eq!((parsed.codec_name, parsed.width, parsed.height), (codec, 64, 64));
            assert_eq!(
                (parsed.time_base_num, parsed.time_base_den, parsed.frame_count),
                (1, 25, 3)
            );
        }
    }

    #[test]
    fn malformed_prefixes_tags_and_time_bases_are_refused() {
        let bytes = header(b"VP90");
        assert!(!probe(b"DKIF"));
        assert!(parse(&bytes[..7]).is_err());
        for end in 8..HEADER_SIZE {
            assert!(parse(&bytes[..end]).is_err(), "accepted IVF header prefix {end}");
        }
        let mut bad = header(b"NOPE");
        assert!(parse(&bad).is_err());
        bad = header(b"AV01");
        bad[16..20].copy_from_slice(&0_u32.to_le_bytes());
        assert!(parse(&bad).is_err());
        bad = header(b"VP80");
        bad[20..24].copy_from_slice(&0_u32.to_le_bytes());
        assert!(parse(&bad).is_err());
        bad = header(b"VP80");
        bad[4..6].copy_from_slice(&1_u16.to_le_bytes());
        assert!(!probe(&bad));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = probe(&data);
            let _ = parse(&data);
        }
    }
}
