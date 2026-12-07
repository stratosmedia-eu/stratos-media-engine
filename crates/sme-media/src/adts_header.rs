// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) 2009 Alex Converse
// Copyright (c) 2008 Baptiste Coudurier <baptiste.coudurier@free.fr>
// Copyright (c) 2009 Alex Converse <alex.converse@gmail.com>
// Derived from: ffmpeg/libavcodec/adts_header.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpeg4audio_sample_rates.h @ 1041abdc962f
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) 2009 Alex Converse
// Copyright (c) 2008 Baptiste Coudurier <baptiste.coudurier@free.fr>
// Copyright (c) 2009 Alex Converse <alex.converse@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported the ADTS fixed-header parser.

//! Parses the fixed AAC ADTS header and its frame metadata, without decoding AAC payloads.

use crate::malformed::Malformed;

/// ADTS fixed and variable header length in bytes (`AV_AAC_ADTS_HEADER_SIZE`).
pub(crate) const HEADER_BYTES: usize = 7;
/// The 13 nonzero `ff_mpeg4audio_sample_rates` entries; indices 13 through 15 are reserved.
const SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350,
];

fn file_offset(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}

struct Bits<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl Bits<'_> {
    fn read(&mut self, count: usize) -> Result<u32, Malformed> {
        let error = Malformed::new(file_offset(self.bytes.len()), "truncated ADTS header");
        let end = self.bit.checked_add(count).ok_or(error)?;
        let available = self.bytes.len().checked_mul(8).ok_or(error)?;
        if end > available {
            return Err(error);
        }
        let mut value = 0_u32;
        while self.bit < end {
            let byte_index = self.bit / 8;
            let shift = 7 - self.bit % 8;
            let byte = self.bytes.get(byte_index).ok_or(error)?;
            value = (value << 1) | u32::from((byte >> shift) & 1);
            self.bit += 1;
        }
        Ok(value)
    }
}

/// Parsed `AACADTSHeaderInfo` fields from `ff_adts_header_parse`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdtsHeader {
    /// MPEG-4 audio object type, one-based from the two-bit profile field.
    pub object_type: u8,
    /// Four-bit sample-frequency table index.
    pub sampling_index: u8,
    /// Three-bit channel configuration (0 means program config element).
    pub channel_configuration: u8,
    /// ADTS protection flag; `true` means no CRC follows this header.
    pub crc_absent: bool,
    /// Number of raw AAC data blocks represented by this ADTS frame.
    pub num_aac_frames: u8,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Samples represented by this ADTS frame.
    pub samples: u32,
    /// Integer bitrate derived from this frame's declared size.
    pub bit_rate: u32,
    /// Total ADTS frame length in bytes, including the header.
    pub frame_length: u32,
}

/// Parse one ADTS header, following FFmpeg's `ff_adts_header_parse` field rules.
///
/// The caller may pass the whole frame or only its seven-byte header. This does not validate the AAC payload or CRC.
pub fn parse(bytes: &[u8]) -> Result<AdtsHeader, Malformed> {
    if bytes.len() < HEADER_BYTES {
        return Err(Malformed::new(file_offset(bytes.len()), "truncated ADTS header"));
    }
    let header_bytes = bytes
        .get(..HEADER_BYTES)
        .ok_or(Malformed::new(0, "truncated ADTS header"))?;
    let mut bits = Bits {
        bytes: header_bytes,
        bit: 0,
    };
    if bits.read(12)? != 0x0fff {
        return Err(Malformed::new(0, "missing ADTS sync word"));
    }
    bits.read(1)?; // ID
    bits.read(2)?; // layer (FFmpeg does not reject nonzero layer bits here)
    let crc_absent = bits.read(1)? != 0;
    let object_type = u8::try_from(bits.read(2)? + 1).map_err(|_| Malformed::new(2, "invalid ADTS object type"))?;
    let sampling_index =
        u8::try_from(bits.read(4)?).map_err(|_| Malformed::new(2, "invalid ADTS sample-rate index"))?;
    let rate_index = usize::from(sampling_index);
    let sample_rate = SAMPLE_RATES
        .get(rate_index)
        .copied()
        .filter(|rate| *rate != 0)
        .ok_or(Malformed::new(2, "reserved ADTS sample-rate index"))?;
    bits.read(1)?; // private bit
    let channel_configuration =
        u8::try_from(bits.read(3)?).map_err(|_| Malformed::new(2, "invalid ADTS channel configuration"))?;
    bits.read(2)?; // original/copy and home
    bits.read(2)?; // copyright identification fields
    let frame_length = bits.read(13)?;
    if frame_length < 7 {
        return Err(Malformed::new(3, "ADTS frame length smaller than header"));
    }
    bits.read(11)?; // buffer fullness
    let raw_data_blocks = bits.read(2)?;
    let num_aac_frames =
        u8::try_from(raw_data_blocks + 1).map_err(|_| Malformed::new(6, "invalid ADTS data-block count"))?;
    let samples = u32::from(num_aac_frames)
        .checked_mul(1024)
        .ok_or(Malformed::new(6, "ADTS sample count overflow"))?;
    let rate_numerator = u64::from(frame_length)
        .checked_mul(8)
        .and_then(|value| value.checked_mul(u64::from(sample_rate)))
        .ok_or(Malformed::new(3, "ADTS bitrate arithmetic overflow"))?;
    let bit_rate = u32::try_from(rate_numerator / u64::from(samples))
        .map_err(|_| Malformed::new(3, "ADTS bitrate is not representable"))?;

    Ok(AdtsHeader {
        object_type,
        sampling_index,
        channel_configuration,
        crc_absent,
        num_aac_frames,
        sample_rate,
        samples,
        bit_rate,
        frame_length,
    })
}

#[cfg(test)]
mod tests {
    use super::{AdtsHeader, HEADER_BYTES, parse};

    const AAC: &[u8] = include_bytes!("../tests/fixtures/adts/aac_stereo_44k.aac");
    const FRAME_SIZES: [u32; 10] = [140, 238, 172, 148, 177, 181, 159, 169, 185, 165];

    #[test]
    fn generated_aac_adts_frames_match_reference_ffprobe() {
        let mut offset = 0_usize;
        for expected_size in FRAME_SIZES {
            let frame = AAC.get(offset..).expect("frame starts inside fixture");
            let header = parse(frame).expect("valid reference-generated ADTS frame");
            let expected = AdtsHeader {
                object_type: 2,
                sampling_index: 4,
                channel_configuration: 2,
                crc_absent: true,
                num_aac_frames: 1,
                sample_rate: 44_100,
                samples: 1024,
                bit_rate: expected_size * 8 * 44_100 / 1024,
                frame_length: expected_size,
            };
            assert_eq!(header, expected);
            let frame_size = usize::try_from(header.frame_length).expect("ADTS frame size fits usize");
            offset = offset.checked_add(frame_size).expect("bounded fixture offset");
        }
        assert_eq!(offset, AAC.len(), "all ffprobe packet sizes consume the fixture");
    }

    #[test]
    fn truncated_headers_report_the_first_missing_byte_and_mutations_are_rejected() {
        let first = AAC.get(..HEADER_BYTES).expect("fixture has a full header");
        for length in 0..HEADER_BYTES {
            let truncated = first.get(..length).expect("valid prefix");
            assert_eq!(
                parse(truncated).expect_err("short header").offset,
                u64::try_from(length).unwrap_or(u64::MAX)
            );
        }

        let mut bad_sync = [0_u8; HEADER_BYTES];
        bad_sync.copy_from_slice(first);
        if let Some(byte) = bad_sync.get_mut(0) {
            *byte = 0;
        }
        assert_eq!(parse(&bad_sync).expect_err("mutated sync").offset, 0);

        let mut reserved_rate = [0_u8; HEADER_BYTES];
        reserved_rate.copy_from_slice(first);
        if let Some(byte) = reserved_rate.get_mut(2) {
            *byte = (*byte & !0x3c) | (15 << 2);
        }
        assert_eq!(parse(&reserved_rate).expect_err("reserved sample rate").offset, 2);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
