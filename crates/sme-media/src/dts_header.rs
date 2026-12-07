// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2004 Gildas Bazin
// Copyright (C) 2004 Benjamin Zores
// Copyright (c) 2006 Benjamin Larsson
// Copyright (C) 2007 Konstantin Shishkov
// Copyright (C) 2006 Benjamin Larssonb
// Copyright (C) 2006 Benjamin Larsson
// Copyright (C) 2016 foo86
// Copyright (c) Stratos Contributors. Modified: ported DTS core header metadata parsing.
// Derived from: ffmpeg/libavcodec/dca.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca_core.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca_syncwords.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca_sample_rate_tab.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dcadata.c @ 1041abdc962f

//! Reads sample rate, channels, bitrate, and frame size from a big-endian DTS core header.

use crate::malformed::Malformed;

pub(crate) const CORE_SYNC_WORD: u32 = 0x7ffe_8001;
/// The parser initializes its bit reader with the fixed core frame header size.
pub(crate) const CORE_HEADER_BYTES: usize = 18;
const CORE_PCM_BLOCK_SAMPLES: u32 = 32;
const CORE_SUBBAND_SAMPLES: u32 = 8;
const SAMPLE_RATES: [u32; 16] = [
    0, 8_000, 16_000, 32_000, 0, 0, 11_025, 22_050, 44_100, 0, 0, 12_000, 24_000, 48_000, 96_000, 192_000,
];
const BIT_RATES: [u32; 32] = [
    32_000, 56_000, 64_000, 96_000, 112_000, 128_000, 192_000, 224_000, 256_000, 320_000, 384_000, 448_000, 512_000,
    576_000, 640_000, 768_000, 896_000, 1_024_000, 1_152_000, 1_280_000, 1_344_000, 1_408_000, 1_411_200, 1_472_000,
    1_536_000, 1_920_000, 2_048_000, 3_072_000, 3_840_000, 1, 2, 3,
];
const CHANNELS_BY_MODE: [u8; 10] = [1, 2, 2, 2, 2, 3, 3, 4, 4, 5];
const BITS_PER_SAMPLE: [u8; 8] = [16, 16, 20, 20, 0, 24, 24, 0];

/// Metadata from one DTS core frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtsHeader {
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Primary channels plus an LFE channel when present.
    pub channels: u8,
    /// Constant bitrate, or `None` for open, variable, or lossless bitrate codes.
    pub bit_rate: Option<u32>,
    /// Core frame size in bytes.
    pub frame_size: u32,
    /// PCM resolution in bits per sample.
    pub bits_per_sample: u8,
    /// Number of PCM samples in one core frame.
    pub samples_per_frame: u32,
    /// `AMODE`, the primary channel arrangement (0 mono … 9 C+L+R+SL+SR).
    pub audio_mode: u8,
    /// An LFE channel is present (`LFF` 1 or 2).
    pub lfe_present: bool,
    /// `EXT_AUDIO`: an XCH, X96 or XXCH extension follows the core in the same frame.
    pub extension_audio_present: bool,
}

impl DtsHeader {
    /// ffprobe's `channel_layout` for a core-only stream, for the arrangements measured against the reference decoder
    /// (`ff_dca_set_channel_layout`, 2026-10-26: mono, stereo, quad(side), 5.0(side), 5.1(side)); `None` otherwise.
    pub fn core_layout(&self) -> Option<&'static str> {
        match (self.audio_mode, self.lfe_present) {
            (0, false) => Some("mono"),
            (2, false) => Some("stereo"),
            (8, false) => Some("quad(side)"),
            (9, false) => Some("5.0(side)"),
            (9, true) => Some("5.1(side)"),
            _ => None,
        }
    }
}

fn malformed(offset: u64, reason: &'static str) -> Malformed {
    Malformed::new(offset, reason)
}

fn read_bits(bytes: &[u8], cursor: &mut usize, count: u8) -> Result<u32, Malformed> {
    let start = *cursor;
    let end = start.checked_add(usize::from(count)).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "DTS bit offset overflow",
        )
    })?;
    let total_bits = bytes.len().checked_mul(8).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "DTS header size overflow",
        )
    })?;
    if end > total_bits {
        return Err(malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated DTS core frame header",
        ));
    }
    let mut value = 0_u32;
    for bit_position in start..end {
        let byte_index = bit_position / 8;
        let bit_index = 7 - (bit_position % 8);
        let bit = bytes
            .get(byte_index)
            .copied()
            .ok_or_else(|| malformed(u64::try_from(bytes.len()).unwrap_or(u64::MAX), "truncated DTS header"))?
            >> bit_index
            & 1;
        value = (value << 1) | u32::from(bit);
    }
    *cursor = end;
    Ok(value)
}

fn skip_bits(bytes: &[u8], cursor: &mut usize, count: u8) -> Result<(), Malformed> {
    let end = cursor.checked_add(usize::from(count)).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "DTS bit offset overflow",
        )
    })?;
    let total_bits = bytes.len().checked_mul(8).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "DTS header size overflow",
        )
    })?;
    if end > total_bits {
        return Err(malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated DTS core frame header",
        ));
    }
    *cursor = end;
    Ok(())
}

/// Parse a canonical big-endian DTS core header (the packet's first frame header).
pub fn parse(bytes: &[u8]) -> Result<DtsHeader, Malformed> {
    let header = bytes.get(..CORE_HEADER_BYTES).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated DTS core frame header",
        )
    })?;
    let mut cursor = 0_usize;
    if read_bits(header, &mut cursor, 32)? != CORE_SYNC_WORD {
        return Err(malformed(0, "invalid DTS core sync word"));
    }
    let _normal_frame = read_bits(header, &mut cursor, 1)?;
    let deficit_samples = read_bits(header, &mut cursor, 5)? + 1;
    if deficit_samples != CORE_PCM_BLOCK_SAMPLES {
        return Err(malformed(4, "invalid DTS deficit sample count"));
    }
    let crc_present = read_bits(header, &mut cursor, 1)? != 0;
    let pcm_blocks = read_bits(header, &mut cursor, 7)? + 1;
    if pcm_blocks & (CORE_SUBBAND_SAMPLES - 1) != 0 {
        return Err(malformed(4, "invalid DTS PCM block count"));
    }
    let frame_size = read_bits(header, &mut cursor, 14)? + 1;
    if frame_size < 96 {
        return Err(malformed(5, "invalid DTS core frame size"));
    }
    let audio_mode =
        usize::try_from(read_bits(header, &mut cursor, 6)?).map_err(|_| malformed(7, "invalid DTS audio mode"))?;
    let primary_channels = *CHANNELS_BY_MODE
        .get(audio_mode)
        .ok_or_else(|| malformed(7, "invalid DTS audio mode"))?;
    let sample_rate_code = usize::try_from(read_bits(header, &mut cursor, 4)?)
        .map_err(|_| malformed(8, "invalid DTS sample-rate code"))?;
    let sample_rate = *SAMPLE_RATES
        .get(sample_rate_code)
        .ok_or_else(|| malformed(8, "invalid DTS sample-rate code"))?;
    if sample_rate == 0 {
        return Err(malformed(8, "reserved DTS sample-rate code"));
    }
    let bit_rate_code =
        usize::try_from(read_bits(header, &mut cursor, 5)?).map_err(|_| malformed(8, "invalid DTS bitrate code"))?;
    let bit_rate_value = *BIT_RATES
        .get(bit_rate_code)
        .ok_or_else(|| malformed(8, "invalid DTS bitrate code"))?;
    if read_bits(header, &mut cursor, 1)? != 0 {
        return Err(malformed(9, "reserved DTS header bit is set"));
    }
    let _drc_present = read_bits(header, &mut cursor, 1)?;
    let _timestamp_present = read_bits(header, &mut cursor, 1)?;
    let _aux_present = read_bits(header, &mut cursor, 1)?;
    let _hdcd_master = read_bits(header, &mut cursor, 1)?;
    let _extension_audio_type = read_bits(header, &mut cursor, 3)?;
    let extension_audio_present = read_bits(header, &mut cursor, 1)? != 0;
    let _sync_ssf = read_bits(header, &mut cursor, 1)?;
    let lfe_present = read_bits(header, &mut cursor, 2)?;
    if lfe_present == 3 {
        return Err(malformed(10, "invalid DTS LFE flag"));
    }
    let _predictor_history = read_bits(header, &mut cursor, 1)?;
    if crc_present {
        skip_bits(header, &mut cursor, 16)?;
    }
    let _filter_perfect = read_bits(header, &mut cursor, 1)?;
    let _encoder_revision = read_bits(header, &mut cursor, 4)?;
    let _copy_history = read_bits(header, &mut cursor, 2)?;
    let pcm_resolution_code = usize::try_from(read_bits(header, &mut cursor, 3)?)
        .map_err(|_| malformed(12, "invalid DTS PCM resolution code"))?;
    let bits_per_sample = *BITS_PER_SAMPLE
        .get(pcm_resolution_code)
        .ok_or_else(|| malformed(12, "invalid DTS PCM resolution code"))?;
    if bits_per_sample == 0 {
        return Err(malformed(12, "reserved DTS PCM resolution code"));
    }
    let _sum_difference_front = read_bits(header, &mut cursor, 1)?;
    let _sum_difference_surround = read_bits(header, &mut cursor, 1)?;
    let _dialog_normalization = read_bits(header, &mut cursor, 4)?;

    let channels = primary_channels
        .checked_add(u8::from(lfe_present != 0))
        .ok_or_else(|| malformed(10, "DTS channel count overflow"))?;
    let samples_per_frame = pcm_blocks
        .checked_mul(CORE_PCM_BLOCK_SAMPLES)
        .ok_or_else(|| malformed(4, "DTS sample count overflow"))?;
    let bit_rate = if bit_rate_code < 29 { Some(bit_rate_value) } else { None };

    Ok(DtsHeader {
        sample_rate,
        channels,
        bit_rate,
        frame_size,
        bits_per_sample,
        samples_per_frame,
        audio_mode: u8::try_from(audio_mode).map_err(|_| malformed(7, "invalid DTS audio mode"))?,
        lfe_present: lfe_present != 0,
        extension_audio_present,
    })
}

#[cfg(test)]
mod tests {
    use super::{CORE_HEADER_BYTES, CORE_SYNC_WORD, DtsHeader, parse};

    const DTS_MKV: &[u8] = include_bytes!("../tests/fixtures/h264_dts.mkv");

    fn first_header(bytes: &[u8]) -> &[u8] {
        let sync = CORE_SYNC_WORD.to_be_bytes();
        let offset = bytes
            .windows(sync.len())
            .position(|window| window == sync)
            .expect("fixture contains a big-endian DTS core sync word");
        bytes.get(offset..).expect("sync word is inside fixture")
    }

    #[test]
    fn first_fixture_frame_matches_ffprobe() {
        let header = parse(first_header(DTS_MKV)).expect("valid DTS core frame");
        assert_eq!(
            header,
            DtsHeader {
                sample_rate: 8_000,
                channels: 1,
                bit_rate: Some(64_000),
                frame_size: 512,
                bits_per_sample: 16,
                samples_per_frame: 512,
                audio_mode: 0,
                lfe_present: false,
                extension_audio_present: false,
            }
        );
        assert_eq!(header.core_layout(), Some("mono"));
    }

    #[test]
    fn truncated_and_mutated_headers_are_rejected() {
        let header = first_header(DTS_MKV)
            .get(..CORE_HEADER_BYTES)
            .expect("fixture contains a full core header");
        for length in 0..CORE_HEADER_BYTES {
            assert!(parse(header.get(..length).expect("valid prefix")).is_err());
        }
        let mut bad_sync = header.to_vec();
        if let Some(byte) = bad_sync.first_mut() {
            *byte = 0;
        }
        assert!(parse(&bad_sync).is_err());

        let mut reserved = header.to_vec();
        if let Some(byte) = reserved.get_mut(9) {
            *byte |= 0x10;
        }
        assert!(parse(&reserved).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }
}
