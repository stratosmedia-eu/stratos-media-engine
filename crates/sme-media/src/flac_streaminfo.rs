// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: ported FLAC STREAMINFO metadata parsing.
// Derived from: ffmpeg/libavcodec/flac.c @ 1041abdc962f

//! Reads codec metadata from a FLAC STREAMINFO block.

use crate::malformed::Malformed;

/// A FLAC STREAMINFO payload is exactly 34 bytes.
const STREAMINFO_BYTES: usize = 34;
/// FFmpeg rejects a maximum block size smaller than the FLAC minimum of 16 samples.
const MIN_BLOCK_SIZE: u16 = 16;
/// FFmpeg rejects a bit depth smaller than four bits per sample.
const MIN_BITS_PER_SAMPLE: u8 = 4;

/// Metadata fields read by `ff_flac_parse_streaminfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlacStreamInfo {
    /// Minimum block size in samples.
    pub min_block_size: u16,
    /// Maximum block size in samples.
    pub max_block_size: u16,
    /// Minimum encoded frame size in bytes; zero means unknown.
    pub min_frame_size: u32,
    /// Maximum encoded frame size in bytes; zero means unknown.
    pub max_frame_size: u32,
    /// Sampling frequency in hertz.
    pub sample_rate: u32,
    /// Number of audio channels.
    pub channels: u8,
    /// Bits per sample.
    pub bits_per_sample: u8,
    /// Total samples as encoded in the 36-bit STREAMINFO field.
    pub total_samples: u64,
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

fn read_bits(bytes: &[u8], start_bit: usize, width: usize) -> Result<u64, Malformed> {
    let mut value = 0_u64;
    for bit_offset in 0..width {
        let absolute_bit = start_bit
            .checked_add(bit_offset)
            .ok_or_else(|| malformed(start_bit / 8, "FLAC STREAMINFO bit offset overflow"))?;
        let byte_offset = absolute_bit / 8;
        let byte = bytes
            .get(byte_offset)
            .copied()
            .ok_or_else(|| malformed(bytes.len(), "truncated FLAC STREAMINFO"))?;
        let shift = 7 - absolute_bit % 8;
        value = value
            .checked_shl(1)
            .and_then(|shifted| shifted.checked_add(u64::from((byte >> shift) & 1)))
            .ok_or_else(|| malformed(byte_offset, "FLAC STREAMINFO field overflow"))?;
    }
    Ok(value)
}

fn read_u16_be(bytes: &[u8], offset: usize) -> Result<u16, Malformed> {
    let second = offset
        .checked_add(1)
        .ok_or_else(|| malformed(offset, "FLAC STREAMINFO offset overflow"))?;
    let first_byte = bytes
        .get(offset)
        .copied()
        .ok_or_else(|| malformed(bytes.len(), "truncated FLAC STREAMINFO"))?;
    let second_byte = bytes
        .get(second)
        .copied()
        .ok_or_else(|| malformed(bytes.len(), "truncated FLAC STREAMINFO"))?;
    Ok(u16::from_be_bytes([first_byte, second_byte]))
}

fn read_u24_be(bytes: &[u8], offset: usize) -> Result<u32, Malformed> {
    let end = offset
        .checked_add(3)
        .ok_or_else(|| malformed(offset, "FLAC STREAMINFO offset overflow"))?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| malformed(bytes.len(), "truncated FLAC STREAMINFO"))?;
    let first = value
        .first()
        .copied()
        .ok_or_else(|| malformed(bytes.len(), "truncated FLAC STREAMINFO"))?;
    let second = value
        .get(1)
        .copied()
        .ok_or_else(|| malformed(bytes.len(), "truncated FLAC STREAMINFO"))?;
    let third = value
        .get(2)
        .copied()
        .ok_or_else(|| malformed(bytes.len(), "truncated FLAC STREAMINFO"))?;
    Ok((u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third))
}

/// Parse the first 34 bytes of a FLAC STREAMINFO payload.
pub fn parse(bytes: &[u8]) -> Result<FlacStreamInfo, Malformed> {
    let payload = bytes
        .get(..STREAMINFO_BYTES)
        .ok_or_else(|| malformed(bytes.len(), "truncated FLAC STREAMINFO"))?;
    let min_block_size = read_u16_be(payload, 0)?;
    let max_block_size = read_u16_be(payload, 2)?;
    if max_block_size < MIN_BLOCK_SIZE {
        return Err(malformed(2, "invalid FLAC maximum block size"));
    }
    let min_frame_size = read_u24_be(payload, 4)?;
    let max_frame_size = read_u24_be(payload, 7)?;
    let sample_rate = u32::try_from(read_bits(payload, 80, 20)?)
        .map_err(|_| malformed(10, "FLAC sample rate is not representable"))?;
    let channels = u8::try_from(read_bits(payload, 100, 3)? + 1)
        .map_err(|_| malformed(12, "FLAC channel count is not representable"))?;
    let bits_per_sample = u8::try_from(read_bits(payload, 103, 5)? + 1)
        .map_err(|_| malformed(12, "FLAC bit depth is not representable"))?;
    if bits_per_sample < MIN_BITS_PER_SAMPLE {
        return Err(malformed(12, "invalid FLAC bits per sample"));
    }
    let total_samples = read_bits(payload, 108, 36)?;

    Ok(FlacStreamInfo {
        min_block_size,
        max_block_size,
        min_frame_size,
        max_frame_size,
        sample_rate,
        channels,
        bits_per_sample,
        total_samples,
    })
}

#[cfg(test)]
mod tests {
    use super::{STREAMINFO_BYTES, parse};

    const OGG_FLAC: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_flac.ogg");
    const GENERATED_FLAC: &[u8] = include_bytes!("../tests/fixtures/audio_flac.flac");

    fn streaminfo(bytes: &[u8]) -> &[u8] {
        let marker = bytes
            .windows(4)
            .position(|window| window == b"fLaC")
            .expect("fixture contains FLAC marker");
        let payload_offset = marker.checked_add(8).expect("fixture offset is bounded");
        let end = payload_offset
            .checked_add(STREAMINFO_BYTES)
            .expect("fixture offset is bounded");
        bytes.get(payload_offset..end).expect("complete STREAMINFO payload")
    }

    #[test]
    fn generated_flac_fields_match_ffprobe() {
        let info = parse(streaminfo(GENERATED_FLAC)).expect("valid generated FLAC STREAMINFO");
        assert_eq!((info.sample_rate, info.channels, info.bits_per_sample), (8_000, 1, 16));
        assert_eq!(info.total_samples, 1_600);
    }

    #[test]
    fn ogg_flac_fields_match_ffprobe_and_keep_encoded_total_samples() {
        let info = parse(streaminfo(OGG_FLAC)).expect("valid Ogg FLAC STREAMINFO");
        assert_eq!((info.sample_rate, info.channels, info.bits_per_sample), (8_000, 1, 16));
        assert_eq!(info.total_samples, 0);
    }

    #[test]
    fn truncated_and_invalid_streaminfo_is_rejected() {
        let payload = streaminfo(GENERATED_FLAC);
        for length in 0..STREAMINFO_BYTES {
            assert_eq!(
                parse(payload.get(..length).expect("valid prefix"))
                    .expect_err("truncated STREAMINFO")
                    .offset,
                u64::try_from(length).unwrap_or(u64::MAX)
            );
        }
        let mut invalid_block_size = payload.to_vec();
        if let Some(field) = invalid_block_size.get_mut(2..4) {
            field.copy_from_slice(&15_u16.to_be_bytes());
        }
        assert!(parse(&invalid_block_size).is_err());

        let mut invalid_bits = payload.to_vec();
        if let Some(field) = invalid_bits.get_mut(12) {
            *field &= 0xfe;
        }
        if let Some(field) = invalid_bits.get_mut(13) {
            *field = (*field & 0x0f) | 0x20;
        }
        assert!(parse(&invalid_bits).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }

    #[test]
    fn block_and_frame_sizes_match_generated_fixture() {
        let info = parse(streaminfo(GENERATED_FLAC)).expect("fixture STREAMINFO");
        assert!(info.max_block_size >= 16);
        assert_eq!(
            (
                info.min_block_size,
                info.max_block_size,
                info.min_frame_size,
                info.max_frame_size
            ),
            (576, 576, 224, 267)
        );
    }
}
