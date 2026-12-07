// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Benjamin Zores <ben@geexbox.org>
// Based upon libdemac from Dave Chapman.
// Copyright (c) Stratos Contributors. Modified: ported Monkey's Audio headers, 2026-10-30.
// Derived from: ffmpeg/libavformat/ape.c @ 1041abdc962f

//! Reads Monkey's Audio legacy and descriptor/header metadata and checks seek-table bounds.

use crate::limits::{MAX_INDEX_ENTRIES, MAX_METADATA_BOX_SIZE};
use crate::malformed::Malformed;

const MIN_VERSION: u16 = 3800;
const MAX_VERSION: u16 = 3990;
const MODERN_VERSION: u16 = 3980;
const MODERN_DESCRIPTOR_SIZE: u32 = 52;
const MODERN_HEADER_SIZE: u32 = 24;
const FLAG_8_BIT: u16 = 1;
const FLAG_PEAK_LEVEL: u16 = 4;
const FLAG_24_BIT: u16 = 8;
const FLAG_SEEK_ELEMENTS: u16 = 16;
const FLAG_CREATE_WAV_HEADER: u16 = 32;

/// APE stream fields derived by `ape_read_header`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApeHeader {
    /// File version, such as 3970 or 3990.
    pub version: u16,
    /// Compression level stored by the format.
    pub compression_level: u16,
    /// Legacy or modern format flags.
    pub format_flags: u16,
    /// Channel count.
    pub channels: u16,
    /// Samples per second.
    pub sample_rate: u32,
    /// Coded bits per sample (8, 16, or 24 for the legacy header).
    pub bits_per_sample: u16,
    /// Samples per full frame.
    pub blocks_per_frame: u32,
    /// Samples in the last frame.
    pub final_frame_blocks: u32,
    /// Number of frames in the stream.
    pub total_frames: u32,
    /// Total sample count, used as stream duration with time base `1/sample_rate`.
    pub total_samples: u64,
    /// First compressed frame position as computed by FFmpeg.
    pub first_frame_offset: u64,
    /// The last frame's offset from the seek table (`firstframe` when there is one frame), as the reader keeps it.
    pub last_frame_offset: i64,
}

/// Parse an APE header and its seek table from the start of a file prefix.
pub fn parse(data: &[u8]) -> Result<ApeHeader, Malformed> {
    let mut cursor = Cursor { data, position: 0 };
    if cursor.take(4)? != b"MAC " {
        return Err(cursor.bad("invalid APE signature"));
    }
    let version = cursor.u16()?;
    if !(MIN_VERSION..=MAX_VERSION).contains(&version) {
        return Err(cursor.bad("unsupported APE version"));
    }

    let (
        descriptor_length,
        header_length,
        seek_table_length,
        wav_header_length,
        compression_level,
        format_flags,
        blocks_per_frame,
        final_frame_blocks,
        total_frames,
        bits_per_sample,
        channels,
        sample_rate,
    ) = if version >= MODERN_VERSION {
        parse_modern(&mut cursor)?
    } else {
        parse_legacy(&mut cursor, version)?
    };

    if total_frames == 0 {
        return Err(cursor.bad("APE file has no frames"));
    }
    if u64::from(total_frames) > MAX_INDEX_ENTRIES {
        return Err(cursor.bad("APE frame count exceeds limit"));
    }
    let table_entries = seek_table_length / 4;
    if table_entries < total_frames {
        return Err(cursor.bad("APE seek table has fewer entries than frames"));
    }
    let table_bytes = usize::try_from(seek_table_length).map_err(|_| cursor.bad("APE seek table size out of range"))?;
    let bit_table_bytes = if version < 3810 {
        usize::try_from(total_frames).map_err(|_| cursor.bad("APE frame count out of range"))?
    } else {
        0
    };
    cursor.ensure(
        table_bytes
            .checked_add(bit_table_bytes)
            .ok_or_else(|| cursor.bad("APE table offset overflow"))?,
    )?;

    let last_frame_offset = check_frame_sizes(
        &cursor,
        first_frame_offset_of(
            descriptor_length,
            header_length,
            seek_table_length,
            wav_header_length,
            version,
            total_frames,
        ),
        total_frames,
    )?;

    let total_samples = if total_frames > 1 {
        u64::from(blocks_per_frame)
            .checked_mul(u64::from(total_frames - 1))
            .and_then(|prior| prior.checked_add(u64::from(final_frame_blocks)))
            .ok_or_else(|| cursor.bad("APE sample count overflow"))?
    } else {
        u64::from(final_frame_blocks)
    };
    let mut first_frame_offset = u64::from(descriptor_length)
        .checked_add(u64::from(header_length))
        .and_then(|offset| offset.checked_add(u64::from(seek_table_length)))
        .and_then(|offset| offset.checked_add(u64::from(wav_header_length)))
        .ok_or_else(|| cursor.bad("APE frame offset overflow"))?;
    if version < 3810 {
        first_frame_offset = first_frame_offset
            .checked_add(u64::from(total_frames))
            .ok_or_else(|| cursor.bad("APE frame offset overflow"))?;
    }

    Ok(ApeHeader {
        version,
        compression_level,
        format_flags,
        channels,
        sample_rate,
        bits_per_sample,
        blocks_per_frame,
        final_frame_blocks,
        total_frames,
        total_samples,
        first_frame_offset,
        last_frame_offset,
    })
}

/// The reader's largest frame: it keeps each frame's size as an `int64_t` and refuses one above `INT_MAX - 3`.
const MAX_FRAME_BYTES: i64 = 0x7FFF_FFFF - 3;

/// The first frame's offset as `ape_read_header` computes it (`firstframe`), for the frame-size check.
fn first_frame_offset_of(
    descriptor_length: u32,
    header_length: u32,
    seek_table_length: u32,
    wav_header_length: u32,
    version: u16,
    total_frames: u32,
) -> i64 {
    let bit_table = if version < 3810 { i64::from(total_frames) } else { 0 };
    i64::from(descriptor_length)
        + i64::from(header_length)
        + i64::from(seek_table_length)
        + i64::from(wav_header_length)
        + bit_table
}

/// Walks the seek table as `ape_read_header` does: frame `i - 1` gets the distance to entry `i` plus its alignment skip
/// (`(pos - first) & 3`), and a size above `INT_MAX - 3` is refused there. Returns the last frame's offset; the last
/// frame's own size depends on the file size and is checked by the caller.
fn check_frame_sizes(cursor: &Cursor<'_>, first: i64, total_frames: u32) -> Result<i64, Malformed> {
    let mut table = Cursor {
        data: cursor.data,
        position: cursor.position,
    };
    table.u32()?; // entry 0: the reader uses `firstframe` instead
    let mut previous = first;
    for _ in 1..total_frames {
        let position = i64::from(table.u32()?);
        let skip = (previous - first) & 3;
        if position - previous + skip > MAX_FRAME_BYTES {
            return Err(table.bad("APE frame larger than the reader allows"));
        }
        previous = position;
    }
    Ok(previous)
}

type HeaderFields = (u32, u32, u32, u32, u16, u16, u32, u32, u32, u16, u16, u32);

fn parse_modern(cursor: &mut Cursor<'_>) -> Result<HeaderFields, Malformed> {
    cursor.u16()?; // padding
    let descriptor_length = cursor.u32()?;
    let header_length = cursor.u32()?;
    let seek_table_length = cursor.u32()?;
    let wav_header_length = cursor.u32()?;
    cursor.u32()?; // audio data length
    cursor.u32()?; // high audio data length
    cursor.u32()?; // WAV tail length
    cursor.skip(16)?; // MD5
    if descriptor_length < MODERN_DESCRIPTOR_SIZE {
        return Err(cursor.bad("short APE descriptor"));
    }
    if u64::from(descriptor_length - MODERN_DESCRIPTOR_SIZE) > MAX_METADATA_BOX_SIZE {
        return Err(cursor.bad("APE descriptor extension exceeds limit"));
    }
    cursor.skip(
        usize::try_from(descriptor_length - MODERN_DESCRIPTOR_SIZE)
            .map_err(|_| cursor.bad("APE descriptor size out of range"))?,
    )?;
    if header_length < MODERN_HEADER_SIZE {
        return Err(cursor.bad("short APE header"));
    }
    if u64::from(header_length) > MAX_METADATA_BOX_SIZE {
        return Err(cursor.bad("APE header exceeds limit"));
    }
    let compression = cursor.u16()?;
    let flags = cursor.u16()?;
    let blocks = cursor.u32()?;
    let final_blocks = cursor.u32()?;
    let frames = cursor.u32()?;
    let bits = cursor.u16()?;
    let channels = cursor.u16()?;
    let rate = cursor.u32()?;
    Ok((
        descriptor_length,
        header_length,
        seek_table_length,
        wav_header_length,
        compression,
        flags,
        blocks,
        final_blocks,
        frames,
        bits,
        channels,
        rate,
    ))
}

fn parse_legacy(cursor: &mut Cursor<'_>, version: u16) -> Result<HeaderFields, Malformed> {
    let compression = cursor.u16()?;
    let flags = cursor.u16()?;
    let channels = cursor.u16()?;
    let rate = cursor.u32()?;
    let wav_header_length = cursor.u32()?;
    cursor.u32()?; // WAV tail length
    let frames = cursor.u32()?;
    let final_blocks = cursor.u32()?;
    let mut header_length = 32u32;
    if flags & FLAG_PEAK_LEVEL != 0 {
        cursor.skip(4)?;
        header_length += 4;
    }
    let seek_table_length = if flags & FLAG_SEEK_ELEMENTS != 0 {
        let entries = cursor.u32()?;
        header_length += 4;
        entries
            .checked_mul(4)
            .ok_or_else(|| cursor.bad("APE seek table length overflow"))?
    } else {
        frames
            .checked_mul(4)
            .ok_or_else(|| cursor.bad("APE seek table length overflow"))?
    };
    if flags & FLAG_CREATE_WAV_HEADER == 0 {
        cursor.skip(usize::try_from(wav_header_length).map_err(|_| cursor.bad("APE WAV header size out of range"))?)?;
    }
    let bits = if flags & FLAG_8_BIT != 0 {
        8
    } else if flags & FLAG_24_BIT != 0 {
        24
    } else {
        16
    };
    let blocks = if version >= 3950 {
        73728 * 4
    } else if version >= 3900 || (version >= 3800 && compression >= 4000) {
        73728
    } else {
        9216
    };
    Ok((
        0,
        header_length,
        seek_table_length,
        wav_header_length,
        compression,
        flags,
        blocks,
        final_blocks,
        frames,
        bits,
        channels,
        rate,
    ))
}

struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], Malformed> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| self.bad("APE offset overflow"))?;
        let bytes = self
            .data
            .get(self.position..end)
            .ok_or_else(|| self.bad("truncated APE header"))?;
        self.position = end;
        Ok(bytes)
    }

    fn skip(&mut self, count: usize) -> Result<(), Malformed> {
        self.take(count).map(|_| ())
    }

    fn ensure(&self, count: usize) -> Result<(), Malformed> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| self.bad("APE offset overflow"))?;
        if self.data.get(self.position..end).is_none() {
            return Err(self.bad("truncated APE seek table"));
        }
        Ok(())
    }

    fn u16(&mut self) -> Result<u16, Malformed> {
        let offset = self.position;
        let bytes = self.take(2)?;
        let raw = <[u8; 2]>::try_from(bytes)
            .map_err(|_| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "truncated APE integer"))?;
        Ok(u16::from_le_bytes(raw))
    }

    fn u32(&mut self) -> Result<u32, Malformed> {
        let offset = self.position;
        let bytes = self.take(4)?;
        let raw = <[u8; 4]>::try_from(bytes)
            .map_err(|_| Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), "truncated APE integer"))?;
        Ok(u32::from_le_bytes(raw))
    }

    fn bad(&self, reason: &'static str) -> Malformed {
        Malformed::new(u64::try_from(self.position).unwrap_or(u64::MAX), reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(bytes: &mut Vec<u8>, values: &[u16]) {
        for value in values {
            bytes.extend(value.to_le_bytes());
        }
    }

    fn u32s(bytes: &mut Vec<u8>, values: &[u32]) {
        for value in values {
            bytes.extend(value.to_le_bytes());
        }
    }

    fn modern() -> Vec<u8> {
        let mut data = b"MAC ".to_vec();
        u16s(&mut data, &[3990, 0]);
        u32s(&mut data, &[52, 24, 4, 0, 8, 0, 0]);
        data.extend([0; 16]);
        u16s(&mut data, &[2000, 0]);
        u32s(&mut data, &[294_912, 1000, 1]);
        u16s(&mut data, &[24, 2]);
        u32s(&mut data, &[48_000, 0]);
        data
    }

    fn legacy() -> Vec<u8> {
        let mut data = b"MAC ".to_vec();
        u16s(&mut data, &[3970, 2000, FLAG_24_BIT | FLAG_SEEK_ELEMENTS, 2]);
        u32s(&mut data, &[44_100, 0, 0, 2, 123, 2, 0, 48]);
        data
    }

    #[test]
    fn legacy_and_modern_headers_and_truncation_are_handled() {
        let header = parse(&modern()).expect("complete v3990 input");
        assert_eq!((header.version, header.compression_level), (3990, 2000));
        assert_eq!(
            (header.channels, header.sample_rate, header.bits_per_sample),
            (2, 48_000, 24)
        );
        assert_eq!(
            (header.total_frames, header.blocks_per_frame, header.total_samples),
            (1, 294_912, 1000)
        );
        assert_eq!(header.first_frame_offset, 80);
        let header = parse(&legacy()).expect("complete v3970 input");
        assert_eq!((header.version, header.bits_per_sample, header.channels), (3970, 24, 2));
        assert_eq!(header.blocks_per_frame, 294_912);
        assert_eq!(header.total_samples, 295_035);
        assert_eq!(header.first_frame_offset, 44);
        let mut bytes = legacy();
        bytes.pop();
        assert_eq!(
            parse(&bytes).expect_err("short table must fail").reason,
            "truncated APE seek table"
        );
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_prefixes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
            let _ = parse(&data);
        }
    }
}
