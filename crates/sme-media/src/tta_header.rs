// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Alex Beregszaszi
// Copyright (c) Stratos Contributors. Modified: ported TTA stream header and seek-table bounds, 2026-10-30.
// Derived from: ffmpeg/libavformat/tta.c @ 1041abdc962f

//! Reads True Audio stream fields and bounds its frame seek table.

use crate::limits::MAX_INDEX_ENTRIES;
use crate::malformed::Malformed;

#[cfg(test)]
const HEADER_SIZE: usize = 22;
const MAX_SAMPLE_RATE: u32 = 1_000_000;
const SAMPLES_PER_FRAME_NUMERATOR: u32 = 256;
const SAMPLES_PER_FRAME_DENOMINATOR: u32 = 245;

/// Stream fields and bounded frame sizes read by FFmpeg's TTA header path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TtaHeader {
    /// TTA format version (1 or 2).
    pub version: u16,
    /// Channel count.
    pub channels: u16,
    /// Coded bits per sample.
    pub bits_per_sample: u16,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Samples per channel, also FFmpeg's stream duration in time base `1/sample_rate`.
    pub total_samples: u32,
    /// Samples in each full frame, using FFmpeg's integer expression `rate * 256 / 245`.
    pub frame_size: u32,
    /// Samples in the final frame (a full frame when the sample count divides evenly).
    pub final_frame_size: u32,
    /// Number of frame entries in the seek table.
    pub total_frames: u32,
    /// Compressed byte size of each frame, as read from the bounded seek table.
    pub frame_sizes: Vec<u32>,
}

/// FFmpeg's TTA probe predicates over the fixed fields it examines.
pub fn probe(data: &[u8]) -> bool {
    if data.len() < 14 || data.get(..4) != Some(b"TTA1") {
        return false;
    }
    let version = read_u16_at(data, 4);
    let channels = read_u16_at(data, 6);
    let bits = read_u16_at(data, 8);
    let rate = read_u32_at(data, 10);
    matches!(version, Some(1 | 2))
        && channels.is_some_and(|value| value > 0)
        && bits.is_some_and(|value| value > 0)
        && rate.is_some_and(|value| value > 0)
}

/// Parse the 22-byte TTA header, derived frame count, and complete bounded seek table.
///
/// Header and seek-table CRCs are consumed but not validated: FFmpeg checks them only when
/// `AV_EF_CRCCHECK` is enabled. Input without the full table is malformed, as in `tta_read_header`.
pub fn parse(data: &[u8]) -> Result<TtaHeader, Malformed> {
    let mut cursor = Cursor { data, position: 0 };
    if cursor.take(4, "truncated TTA signature")? != b"TTA1" {
        return Err(cursor.bad("invalid TTA signature"));
    }
    let version = cursor.u16("truncated TTA version")?;
    let channels = cursor.u16("truncated TTA channels")?;
    let bits_per_sample = cursor.u16("truncated TTA sample width")?;
    let sample_rate = cursor.u32("truncated TTA sample rate")?;
    let total_samples = cursor.u32("truncated TTA sample count")?;
    let _header_crc = cursor.u32("truncated TTA header CRC")?;

    if !matches!(version, 1 | 2) || channels == 0 || bits_per_sample == 0 || sample_rate == 0 {
        return Err(cursor.bad("invalid TTA stream fields"));
    }
    if sample_rate > MAX_SAMPLE_RATE {
        return Err(cursor.bad("TTA sample rate exceeds FFmpeg limit"));
    }
    if total_samples == 0 {
        return Err(cursor.bad("TTA sample count is zero"));
    }

    // The upstream multiplication is signed 32-bit; the one-million Hz guard keeps it in range.
    let frame_size = sample_rate
        .checked_mul(SAMPLES_PER_FRAME_NUMERATOR)
        .ok_or_else(|| cursor.bad("TTA frame size overflow"))?
        / SAMPLES_PER_FRAME_DENOMINATOR;
    if frame_size == 0 {
        return Err(cursor.bad("TTA frame size is zero"));
    }
    let remainder = total_samples % frame_size;
    let final_frame_size = if remainder == 0 { frame_size } else { remainder };
    let whole_frames = total_samples / frame_size;
    let total_frames = whole_frames
        .checked_add(u32::from(final_frame_size < frame_size))
        .ok_or_else(|| cursor.bad("TTA frame count overflow"))?;
    if total_frames == 0 || u64::from(total_frames) > MAX_INDEX_ENTRIES {
        return Err(cursor.bad("TTA frame count exceeds index limit"));
    }

    // FFmpeg reads one little-endian size per frame, then a four-byte table CRC.
    let count = usize::try_from(total_frames).map_err(|_| cursor.bad("TTA frame count out of range"))?;
    let table_size = count
        .checked_mul(4)
        .and_then(|size| size.checked_add(4))
        .ok_or_else(|| cursor.bad("TTA seek table size overflow"))?;
    cursor.ensure(table_size, "truncated TTA seek table")?;
    let mut frame_sizes = Vec::new();
    frame_sizes
        .try_reserve_exact(count)
        .map_err(|_| cursor.bad("TTA seek table allocation failed"))?;
    for _ in 0..count {
        frame_sizes.push(cursor.u32("truncated TTA seek table")?);
    }
    let _seek_table_crc = cursor.u32("truncated TTA seek table CRC")?;

    Ok(TtaHeader {
        version,
        channels,
        bits_per_sample,
        sample_rate,
        total_samples,
        frame_size,
        final_frame_size,
        total_frames,
        frame_sizes,
    })
}

fn read_u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let bytes: [u8; 2] = data.get(offset..end)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = data.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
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

    fn ensure(&self, size: usize, reason: &'static str) -> Result<(), Malformed> {
        let end = self.position.checked_add(size).ok_or_else(|| self.bad(reason))?;
        if end > self.data.len() {
            return Err(self.bad(reason));
        }
        Ok(())
    }

    fn u16(&mut self, reason: &'static str) -> Result<u16, Malformed> {
        let bytes: [u8; 2] = self.take(2, reason)?.try_into().map_err(|_| self.bad(reason))?;
        Ok(u16::from_le_bytes(bytes))
    }

    fn u32(&mut self, reason: &'static str) -> Result<u32, Malformed> {
        let bytes: [u8; 4] = self.take(4, reason)?.try_into().map_err(|_| self.bad(reason))?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn bad(&self, reason: &'static str) -> Malformed {
        Malformed::new(u64::try_from(self.position).unwrap_or(u64::MAX), reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONO: &[u8] = include_bytes!("../tests/fixtures/tta/mono_44100.tta");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/tta/stereo_48000.tta");

    #[test]
    fn reference_streams_match_probe_fields_and_frame_counts() {
        assert!(probe(MONO));
        let mono = parse(MONO).expect("complete mono reference stream");
        assert_eq!((mono.sample_rate, mono.channels, mono.bits_per_sample), (44_100, 1, 16));
        assert_eq!((mono.total_samples, mono.total_frames), (92_610, 3));
        assert_eq!(mono.frame_size, 46_080);
        assert_eq!(mono.final_frame_size, 450);
        assert_eq!(mono.frame_sizes.len(), 3);

        assert!(probe(STEREO));
        let stereo = parse(STEREO).expect("complete stereo reference stream");
        assert_eq!(
            (stereo.sample_rate, stereo.channels, stereo.bits_per_sample),
            (48_000, 2, 16)
        );
        assert_eq!((stereo.total_samples, stereo.total_frames), (57_600, 2));
        assert_eq!(stereo.frame_size, 50_155);
        assert_eq!(stereo.final_frame_size, 7_445);
        assert_eq!(stereo.frame_sizes.len(), 2);
    }

    #[test]
    fn probe_and_header_reject_bad_fixed_fields_and_truncated_tables() {
        assert!(!probe(b"TTA1"));
        assert!(!probe(b"NOPE\x01\0\x01\0\x10\0\x44\xac\0\0"));
        for (offset, bytes) in [
            (4, &[0, 0][..]),
            (6, &[0, 0]),
            (8, &[0, 0]),
            (10, &[0; 4]),
            (14, &[0; 4]),
        ] {
            let mut mutated = MONO.to_vec();
            mutated[offset..offset + bytes.len()].copy_from_slice(bytes);
            assert!(parse(&mutated).is_err());
        }
        assert!(parse(&MONO[..HEADER_SIZE + 3 * 4 + 3]).is_err());
    }

    #[test]
    fn every_fixture_prefix_truncation_is_rejected() {
        let mono_end = HEADER_SIZE + 3 * 4 + 4;
        for length in 0..mono_end {
            assert!(
                parse(&MONO[..length]).is_err(),
                "accepted mono prefix of {length} bytes"
            );
        }
        assert!(parse(&MONO[..mono_end]).is_ok());

        let stereo_end = HEADER_SIZE + 2 * 4 + 4;
        for length in 0..stereo_end {
            assert!(
                parse(&STEREO[..length]).is_err(),
                "accepted stereo prefix of {length} bytes"
            );
        }
        assert!(parse(&STEREO[..stereo_end]).is_ok());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&data);
            let _ = probe(&data);
        }
    }
}
