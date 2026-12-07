// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Konstantin Shishkov
// Copyright (c) 2000,2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported Musepack SV8 header parsing, 2026-10-30.
// Derived from: ffmpeg/libavformat/mpc8.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/aviobuf.c @ 1041abdc962f

//! Reads the Musepack SV8 stream header and bounds seek-table metadata.

use crate::limits::{MAX_BOXES, MAX_INDEX_ENTRIES, MAX_METADATA_BOX_SIZE};
use crate::malformed::Malformed;

const MAGIC: &[u8; 4] = b"MPCK";
const SH: &[u8; 2] = b"SH";
const SO: &[u8; 2] = b"SO";
const SE: &[u8; 2] = b"SE";
const SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 37_800, 32_000];
const FRAME_SIZE: u32 = 1152;
const SEEK_TABLE_MAX_BYTES: u64 = 2_147_483_647 / 10;

/// Values selected from FFmpeg's `SH` stream-header packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mpc8Header {
    /// Stream-header version (currently 8).
    pub version: u8,
    /// Total decoded samples.
    pub samples: u64,
    /// Initial silence sample count; FFmpeg reads and discards this field.
    pub silence_samples: u64,
    /// Sample rate from the three high bits of extradata byte zero.
    pub sample_rate: u32,
    /// Channel count from the four high bits of extradata byte one.
    pub channels: u8,
    /// Codec frame size selected by the low bits of extradata byte one.
    pub frame_size: u32,
    /// FFmpeg's stream duration in frame based time-base units.
    pub duration_frames: u64,
    /// The two codec extradata bytes.
    pub extradata: [u8; 2],
}

/// Check for an SV8 signature and complete `SH` probe packet.
pub fn probe(data: &[u8]) -> bool {
    if data.len() < 16 || data.get(..4) != Some(MAGIC.as_slice()) {
        return false;
    }
    let mut cursor = Cursor { data, position: 4 };
    for _ in 0..MAX_BOXES {
        let Ok(tag) = cursor.array::<2>() else { return false };
        if !uppercase_tag(&tag) {
            return false;
        }
        let Ok((size, varint_bytes)) = cursor.varint() else {
            return false;
        };
        let Some(size) = size.checked_sub(u64::try_from(varint_bytes).unwrap_or(u64::MAX)) else {
            return false;
        };
        if size < 2 {
            return false;
        }
        let remaining = data.len().saturating_sub(cursor.position);
        if u64::try_from(remaining)
            .ok()
            .and_then(|n| n.checked_add(2))
            .is_some_and(|n| size >= n)
        {
            return false;
        }
        if tag == *SH {
            if !(11..=28).contains(&size) {
                return false;
            }
            return data
                .get(cursor.position..cursor.position.saturating_add(4))
                .is_some_and(|crc| crc.iter().any(|byte| *byte != 0));
        }
        let Ok(skip) = usize::try_from(size - 2) else {
            return false;
        };
        if cursor.skip(skip).is_err() {
            return false;
        }
    }
    false
}

/// Parse the file prefix through the first `SH` packet; audio and `SE` packets need not be present.
pub fn parse(data: &[u8]) -> Result<Mpc8Header, Malformed> {
    let mut cursor = Cursor { data, position: 0 };
    if cursor.take(4)? != MAGIC {
        return Err(cursor.bad("invalid Musepack SV8 signature"));
    }
    for _ in 0..MAX_BOXES {
        let chunk_offset = cursor.position;
        let tag = cursor.array::<2>()?;
        if !uppercase_tag(&tag) {
            return Err(cursor.bad("invalid Musepack SV8 chunk tag"));
        }
        let (size, varint_bytes) = cursor.varint()?;
        let header_size = 2_u64 + u64::try_from(varint_bytes).unwrap_or(u64::MAX);
        let payload_size = size
            .checked_sub(header_size)
            .ok_or_else(|| cursor.bad("Musepack SV8 chunk is smaller than its header"))?;
        if payload_size > MAX_METADATA_BOX_SIZE {
            return Err(cursor.bad("Musepack SV8 chunk exceeds the metadata limit"));
        }
        let payload_size = usize::try_from(payload_size).map_err(|_| cursor.bad("chunk size is out of range"))?;
        if tag == *SH {
            return parse_stream_header(cursor.take(payload_size)?, chunk_offset);
        }
        if tag == *SO || tag == *SE {
            return Err(Malformed::new(
                u64::try_from(chunk_offset).unwrap_or(u64::MAX),
                "Musepack SV8 seek-table or stream-end packet precedes the stream header",
            ));
        }
        cursor.skip(payload_size)?;
    }
    Err(cursor.bad("Musepack SV8 chunk count exceeds limit"))
}

/// Apply FFmpeg's seek-table size and entry-count bounds without allocating an index.
pub fn parse_seektable(data: &[u8], samples: u64) -> Result<u64, Malformed> {
    let size = u64::try_from(data.len()).unwrap_or(u64::MAX);
    if size == 0 || size > SEEK_TABLE_MAX_BYTES || size > MAX_METADATA_BOX_SIZE {
        return Err(Malformed::new(0, "Musepack SV8 seek-table size exceeds limit"));
    }
    let entries = BitCursor { data, position: 0 }.varint()?;
    if entries > u64::from(u32::MAX) / 4 || entries > samples / u64::from(FRAME_SIZE) || entries > MAX_INDEX_ENTRIES {
        return Err(Malformed::new(0, "Musepack SV8 seek-table entry count exceeds limit"));
    }
    Ok(entries)
}

fn parse_stream_header(data: &[u8], offset: usize) -> Result<Mpc8Header, Malformed> {
    let mut cursor = Cursor { data, position: 0 };
    cursor.skip(4)?; // FFmpeg skips the CRC; mpc8_probe requires it to be nonzero.
    let version = cursor.byte()?;
    if version != 8 {
        return Err(Malformed::new(
            u64::try_from(offset).unwrap_or(u64::MAX),
            "unsupported Musepack SV8 version",
        ));
    }
    let (samples, _) = cursor.varint()?;
    if samples > 9_223_372_036_854_775_807 {
        return Err(cursor.bad("Musepack SV8 sample count exceeds the demuxer's signed range"));
    }
    let (silence_samples, _) = cursor.varint()?;
    let extra = cursor.array::<2>()?;
    let rate_index = usize::from(extra[0] >> 5);
    let sample_rate = SAMPLE_RATES
        .get(rate_index)
        .copied()
        .ok_or_else(|| cursor.bad("unsupported Musepack SV8 sample rate"))?;
    let frame_size = FRAME_SIZE
        .checked_shl(u32::from(extra[1] & 3) * 2)
        .ok_or_else(|| cursor.bad("Musepack SV8 frame size overflow"))?;
    Ok(Mpc8Header {
        version,
        samples,
        silence_samples,
        sample_rate,
        channels: (extra[1] >> 4) + 1,
        frame_size,
        duration_frames: samples / u64::from(frame_size),
        extradata: extra,
    })
}

fn uppercase_tag(tag: &[u8; 2]) -> bool {
    tag.iter().all(|byte| byte.is_ascii_uppercase())
}

struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn take(&mut self, size: usize) -> Result<&[u8], Malformed> {
        let end = self
            .position
            .checked_add(size)
            .ok_or_else(|| self.bad("Musepack offset overflow"))?;
        let bytes = self
            .data
            .get(self.position..end)
            .ok_or_else(|| self.bad("truncated Musepack SV8 header"))?;
        self.position = end;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Malformed> {
        let offset = self.position;
        <[u8; N]>::try_from(self.take(N)?)
            .map_err(|_| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "truncated Musepack field"))
    }

    fn skip(&mut self, size: usize) -> Result<(), Malformed> {
        self.take(size).map(|_| ())
    }

    fn byte(&mut self) -> Result<u8, Malformed> {
        let offset = self.position;
        self.take(1)?
            .first()
            .copied()
            .ok_or_else(|| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "truncated Musepack byte"))
    }

    fn varint(&mut self) -> Result<(u64, usize), Malformed> {
        let start = self.position;
        let mut value = 0_u64;
        for _ in 0..10 {
            let byte = self.byte()?;
            value = value
                .checked_mul(128)
                .and_then(|n| n.checked_add(u64::from(byte & 0x7f)))
                .ok_or_else(|| Malformed::new(u64::try_from(start).unwrap_or(u64::MAX), "Musepack varint overflow"))?;
            if byte & 0x80 == 0 {
                return Ok((value, self.position - start));
            }
        }
        Err(Malformed::new(
            u64::try_from(start).unwrap_or(u64::MAX),
            "Musepack varint exceeds 10 bytes",
        ))
    }

    fn bad(&self, reason: &'static str) -> Malformed {
        Malformed::new(u64::try_from(self.position).unwrap_or(u64::MAX), reason)
    }
}

struct BitCursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl BitCursor<'_> {
    fn bit(&mut self) -> Result<bool, Malformed> {
        let index = self.position / 8;
        let shift = 7 - self.position % 8;
        let byte = self
            .data
            .get(index)
            .copied()
            .ok_or_else(|| Malformed::new(u64::try_from(index).unwrap_or(u64::MAX), "truncated seek-table bits"))?;
        self.position = self
            .position
            .checked_add(1)
            .ok_or_else(|| Malformed::new(u64::MAX, "bit offset overflow"))?;
        Ok(byte & (1 << shift) != 0)
    }

    fn bits(&mut self, count: u8) -> Result<u64, Malformed> {
        let mut value = 0_u64;
        for _ in 0..count {
            value = (value << 1) | u64::from(self.bit()?);
        }
        Ok(value)
    }

    fn varint(mut self) -> Result<u64, Malformed> {
        let mut value = 0_u64;
        let mut groups = 0_u8;
        loop {
            let more = self.bit()?;
            if !more || groups == 8 {
                break;
            }
            value = value
                .checked_mul(128)
                .and_then(|n| n.checked_add(self.bits(7).ok()?))
                .ok_or_else(|| Malformed::new(0, "seek-table varint overflow"))?;
            groups += 1;
        }
        value
            .checked_mul(128)
            .and_then(|n| n.checked_add(self.bits(7).ok()?))
            .ok_or_else(|| Malformed::new(0, "seek-table varint overflow"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_match_reference_fields_for_each_rate_and_frame_shift() {
        let cases: [(&[u8], u32, u32, u64, u64); 4] = [
            (
                include_bytes!("../tests/fixtures/mpc8/sv8_44100.mpc").as_slice(),
                44_100,
                1152,
                2304,
                2,
            ),
            (
                include_bytes!("../tests/fixtures/mpc8/sv8_48000.mpc").as_slice(),
                48_000,
                4608,
                9216,
                2,
            ),
            (
                include_bytes!("../tests/fixtures/mpc8/sv8_37800.mpc").as_slice(),
                37_800,
                18_432,
                55_296,
                3,
            ),
            (
                include_bytes!("../tests/fixtures/mpc8/sv8_32000.mpc").as_slice(),
                32_000,
                73_728,
                147_456,
                2,
            ),
        ];
        for (bytes, rate, frame_size, samples, duration) in cases {
            let header = parse(bytes).expect("hand-built SH packet");
            assert_eq!((header.sample_rate, header.channels), (rate, 2));
            assert_eq!(
                (header.frame_size, header.samples, header.duration_frames),
                (frame_size, samples, duration)
            );
        }
    }

    #[test]
    fn probe_varints_seektable_bounds_and_prefix_behavior() {
        let bytes = include_bytes!("../tests/fixtures/mpc8/sv8_44100.mpc");
        assert!(probe(bytes));
        assert!(parse(bytes.get(..17).expect("complete SH chunk")).is_ok());
        assert!(!probe(&bytes[..15]));
        assert!(parse(b"MPCKSE\x03").is_err());
        assert_eq!(
            Cursor {
                data: &[0x81, 0],
                position: 0
            }
            .varint()
            .map(|v| v.0),
            Ok(128)
        );
        assert!(
            Cursor {
                data: &[0x81; 11],
                position: 0
            }
            .varint()
            .is_err()
        );
        assert_eq!(parse_seektable(&[0; 4], 0), Ok(0));
        assert!(parse_seektable(&[0xbd, 0x84, 0x41], u64::MAX).is_err());
        assert!(parse_seektable(&[], 0).is_err());
    }

    #[test]
    fn all_truncations_mutations_and_random_prefixes_return_without_panicking() {
        let bytes = include_bytes!("../tests/fixtures/mpc8/sv8_44100.mpc");
        for end in 0..bytes.len() {
            let _ = parse(&bytes[..end]);
        }
        for index in 0..bytes.len() {
            let mut changed = bytes.to_vec();
            changed[index] ^= 0x80;
            let _ = parse(&changed);
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_prefixes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&data);
            let _ = probe(&data);
        }
    }
}
