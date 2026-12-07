// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2014 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported DSF stream fields and bounded chunk header, 2026-10-30.
// Derived from: ffmpeg/libavformat/dsfdec.c @ 1041abdc962f

//! Reads DSF DSD/fmt/data chunk fields without touching audio payload or ID3 metadata.

use crate::malformed::Malformed;

const DSD_CHUNK_SIZE: u64 = 28;
const FMT_CHUNK_SIZE: u64 = 52;
const FMT_CHUNK_OFFSET: usize = 28;
const DATA_CHUNK_OFFSET: usize = 80;
const DATA_HEADER_SIZE: u64 = 12;

/// DSF stream fields selected by FFmpeg's `dsf_read_header`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DsfHeader {
    /// Declared file size from the DSD chunk.
    pub file_size: u64,
    /// ID3 metadata byte offset from the DSD chunk; zero means no metadata pointer.
    pub metadata_offset: u64,
    /// DSF channel type (1 mono, 2 stereo, 3 surround, 4 quad, 5 4.0, 6 5.0 back, 7 5.1 back).
    pub channel_type: u32,
    /// Channel count, cross-checked against known channel types.
    pub channels: u32,
    /// Output sample rate: DSF's DSD bit clock divided by 8 as FFmpeg does.
    pub sample_rate: u32,
    /// Codec name chosen from the `bits_per_sample` field (1 = LSBF, 8 = MSBF).
    pub codec_name: &'static str,
    /// DSD bit count per channel from the fmt chunk.
    pub sample_count: u64,
    /// FFmpeg's expected audio payload bytes, preserving its divide-before-multiply order.
    pub audio_size: u64,
    /// Per-channel DSF block size multiplied by channels, as FFmpeg stores `block_align`.
    pub block_align: u32,
    /// Data bytes after the 12-byte data chunk header.
    pub data_size: u64,
    /// Absolute end offset of the data chunk, checked for overflow.
    pub data_end: u64,
}

/// FFmpeg's DSF probe: signature and fixed DSD chunk length.
pub fn probe(data: &[u8]) -> bool {
    data.len() >= 12 && data.get(..4) == Some(b"DSD ") && read_u64_at(data, 4) == Some(DSD_CHUNK_SIZE)
}

/// Parse the fixed DSD, fmt and data chunk headers at the start of a DSF file.
///
/// Unknown channel types are refused: FFmpeg logs a request-sample warning and continues with
/// an unspecified layout for them. No ID3 bytes or data payload are dereferenced here.
pub fn parse(data: &[u8]) -> Result<DsfHeader, Malformed> {
    let mut cursor = Cursor { data, position: 0 };
    if cursor.take(4, "truncated DSF signature")? != b"DSD " {
        return Err(cursor.bad("invalid DSF signature"));
    }
    if cursor.u64("truncated DSF chunk size")? != DSD_CHUNK_SIZE {
        return Err(cursor.bad("invalid DSF DSD chunk size"));
    }
    let file_size = cursor.u64("truncated DSF file size")?;
    let metadata_offset = cursor.u64("truncated DSF metadata offset")?;

    if cursor.take(4, "truncated DSF fmt chunk id")? != b"fmt "
        || cursor.u64("truncated DSF fmt chunk size")? != FMT_CHUNK_SIZE
    {
        return Err(cursor.bad("invalid DSF fmt chunk"));
    }
    if cursor.u32("truncated DSF format version")? != 1 {
        return Err(cursor.bad("unsupported DSF format version"));
    }
    if cursor.u32("truncated DSF format id")? != 0 {
        return Err(cursor.bad("unsupported DSF format id"));
    }

    let channel_type = cursor.u32("truncated DSF channel type")?;
    let channels = cursor.u32("truncated DSF channel count")?;
    let expected_channels =
        dsf_channel_count(channel_type).ok_or_else(|| cursor.bad("unsupported DSF channel type"))?;
    if channels == 0 || channels != expected_channels {
        return Err(cursor.bad("DSF channel type and count disagree"));
    }

    let dsd_bit_clock = cursor.u32("truncated DSF sample rate")?;
    let sample_rate = dsd_bit_clock / 8;
    let bit_order = cursor.u32("truncated DSF bit order")?;
    let codec_name = match bit_order {
        1 => "dsd_lsbf_planar",
        8 => "dsd_msbf_planar",
        _ => return Err(cursor.bad("unsupported DSF DSD bit order")),
    };
    let sample_count = cursor.u64("truncated DSF sample count")?;
    let audio_size = (sample_count / 8)
        .checked_mul(u64::from(channels))
        .ok_or_else(|| cursor.bad("DSF audio size overflow"))?;
    let per_channel_block = cursor.u32("truncated DSF block size")?;
    let channel_count = i32::try_from(channels).map_err(|_| cursor.bad("DSF channel count out of range"))?;
    if per_channel_block == 0 || per_channel_block > u32::try_from(i32::MAX / channel_count).unwrap_or(0) {
        return Err(cursor.bad("invalid DSF block size"));
    }
    let block_align = per_channel_block
        .checked_mul(channels)
        .ok_or_else(|| cursor.bad("DSF block alignment overflow"))?;
    let _reserved = cursor.u32("truncated DSF reserved field")?;
    if cursor.position != DATA_CHUNK_OFFSET
        || cursor.position != FMT_CHUNK_OFFSET + usize::try_from(FMT_CHUNK_SIZE).unwrap_or(usize::MAX)
    {
        return Err(cursor.bad("invalid DSF fmt chunk layout"));
    }

    if cursor.take(4, "truncated DSF data chunk id")? != b"data" {
        return Err(cursor.bad("invalid DSF data chunk id"));
    }
    let data_chunk_size = cursor.u64("truncated DSF data chunk size")?;
    let data_size = data_chunk_size
        .checked_sub(DATA_HEADER_SIZE)
        .ok_or_else(|| cursor.bad("DSF data chunk is shorter than its header"))?;
    let data_end = u64::try_from(DATA_CHUNK_OFFSET)
        .ok()
        .and_then(|offset| offset.checked_add(data_chunk_size))
        .ok_or_else(|| cursor.bad("DSF data end offset overflow"))?;

    Ok(DsfHeader {
        file_size,
        metadata_offset,
        channel_type,
        channels,
        sample_rate,
        codec_name,
        sample_count,
        audio_size,
        block_align,
        data_size,
        data_end,
    })
}

fn dsf_channel_count(channel_type: u32) -> Option<u32> {
    match channel_type {
        1 => Some(1),
        2 => Some(2),
        3 => Some(3),
        4 | 5 => Some(4),
        6 => Some(5),
        7 => Some(6),
        _ => None,
    }
}

fn read_u64_at(data: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let bytes: [u8; 8] = data.get(offset..end)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn take(&mut self, size: usize, reason: &'static str) -> Result<&[u8], Malformed> {
        let end = self.position.checked_add(size).ok_or_else(|| self.bad(reason))?;
        let bytes = self.data.get(self.position..end).ok_or_else(|| self.bad(reason))?;
        self.position = end;
        Ok(bytes)
    }

    fn u32(&mut self, reason: &'static str) -> Result<u32, Malformed> {
        let bytes: [u8; 4] = self.take(4, reason)?.try_into().map_err(|_| self.bad(reason))?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self, reason: &'static str) -> Result<u64, Malformed> {
        let bytes: [u8; 8] = self.take(8, reason)?.try_into().map_err(|_| self.bad(reason))?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn bad(&self, reason: &'static str) -> Malformed {
        Malformed::new(u64::try_from(self.position).unwrap_or(u64::MAX), reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSBF_MONO: &[u8] = include_bytes!("../tests/fixtures/dsf/lsbf_mono.dsf");
    const MSBF_STEREO: &[u8] = include_bytes!("../tests/fixtures/dsf/msbf_stereo_id3.dsf");

    #[test]
    fn hand_built_fixtures_match_dsf_stream_fields() {
        assert!(probe(LSBF_MONO));
        let mono = parse(LSBF_MONO).expect("complete hand-built DSF mono header");
        assert_eq!(
            (mono.codec_name, mono.sample_rate, mono.channels),
            ("dsd_lsbf_planar", 352_800, 1)
        );
        assert_eq!(
            (mono.audio_size, mono.data_size, mono.block_align),
            (4_096, 4_096, 4_096)
        );
        assert_eq!(mono.metadata_offset, 0);

        assert!(probe(MSBF_STEREO));
        let stereo = parse(MSBF_STEREO).expect("complete hand-built DSF stereo header");
        assert_eq!(
            (stereo.codec_name, stereo.sample_rate, stereo.channels),
            ("dsd_msbf_planar", 352_800, 2)
        );
        assert_eq!(
            (stereo.audio_size, stereo.data_size, stereo.block_align),
            (8_192, 8_192, 8_192)
        );
        assert_eq!(stereo.metadata_offset, 8_284);
    }

    #[test]
    fn malformed_chunk_fields_are_refused() {
        assert!(!probe(b"DSD "));
        assert!(!probe(b"NOPE\x1c\0\0\0\0\0\0\0"));
        for (offset, bytes) in [
            (0, b"NOPE".as_slice()),
            (28, b"junk"),
            (40, &[2, 0, 0, 0]),
            (44, &[1, 0, 0, 0]),
            (48, &[0, 0, 0, 0]),
            (52, &[0, 0, 0, 0]),
            (60, &[0, 0, 0, 0]),
            (72, &[0; 4]),
            (80, b"junk"),
            (84, &[0; 8]),
        ] {
            let mut changed = LSBF_MONO.to_vec();
            changed[offset..offset + bytes.len()].copy_from_slice(bytes);
            assert!(parse(&changed).is_err());
        }
    }

    #[test]
    fn fixed_headers_accept_only_complete_prefixes() {
        for length in 0..92 {
            assert!(
                parse(&LSBF_MONO[..length]).is_err(),
                "accepted prefix of {length} bytes"
            );
        }
        assert!(parse(&LSBF_MONO[..92]).is_ok());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = probe(&data);
            let _ = parse(&data);
        }
    }
}
