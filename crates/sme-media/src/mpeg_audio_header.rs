// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported MPEG audio header metadata parsing.
// Derived from: ffmpeg/libavcodec/mpegaudiodecheader.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodecheader.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiotabs.h @ 1041abdc962f

//! Parses MPEG audio frame headers (Layer I, II and III), without decoding frame payloads.

use crate::malformed::Malformed;

/// MPEG-1, Layer I/II/III bitrate table in kbit/s; index 0 is free format.
const BITRATES_MPEG1: [[u16; 15]; 3] = [
    [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
    [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
    [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
];
/// MPEG-2/2.5, Layer I/II/III bitrate table in kbit/s; index 0 is free format.
const BITRATES_LSF: [[u16; 15]; 3] = [
    [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
];
/// `ff_mpa_freq_tab` values before the MPEG version divisor.
const SAMPLE_RATES: [u32; 3] = [44_100, 48_000, 32_000];

/// Parsed fields from `MPADecodeHeader` needed by stream and frame inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MpegAudioHeader {
    /// MPEG version ID from the header: 3=MPEG-1, 2=MPEG-2, 0=MPEG-2.5.
    pub version_id: u8,
    /// Audio layer, 1 through 3.
    pub layer: u8,
    /// Sample-rate table index after MPEG version scaling (0 through 8).
    pub sample_rate_index: u8,
    /// Sampling frequency in Hz.
    pub sample_rate: u32,
    /// Mono is one channel; all other channel modes are two.
    pub channels: u8,
    /// Bitrate in bits per second; absent for free-format headers.
    pub bit_rate: Option<u32>,
    /// Frame size in bytes including header/padding; absent for free-format headers.
    pub frame_size: Option<u32>,
    /// Samples in one audio frame.
    pub samples_per_frame: u16,
}

fn malformed(offset: u64, reason: &'static str) -> Malformed {
    Malformed::new(offset, reason)
}

/// Decode one four-byte MPEG audio header following `avpriv_mpegaudio_decode_header`.
pub fn parse(bytes: &[u8]) -> Result<MpegAudioHeader, Malformed> {
    let header_bytes = bytes.get(..4).ok_or_else(|| {
        malformed(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated MPEG audio header",
        )
    })?;
    let header_array: [u8; 4] = header_bytes
        .try_into()
        .map_err(|_| malformed(0, "truncated MPEG audio header"))?;
    let header = u32::from_be_bytes(header_array);

    if header & 0xffe0_0000 != 0xffe0_0000 {
        return Err(malformed(0, "missing MPEG audio sync word"));
    }
    let version_id = u8::try_from((header >> 19) & 3).map_err(|_| malformed(1, "invalid MPEG version"))?;
    if version_id == 1 {
        return Err(malformed(1, "reserved MPEG version"));
    }
    let layer_bits = u8::try_from((header >> 17) & 3).map_err(|_| malformed(1, "invalid MPEG layer"))?;
    if layer_bits == 0 {
        return Err(malformed(1, "reserved MPEG layer"));
    }
    let layer = 4_u8
        .checked_sub(layer_bits)
        .ok_or_else(|| malformed(1, "invalid MPEG layer"))?;
    let bit_rate_index = u8::try_from((header >> 12) & 0xf).map_err(|_| malformed(2, "invalid MPEG bitrate index"))?;
    if bit_rate_index == 15 {
        return Err(malformed(2, "reserved MPEG bitrate index"));
    }
    let frequency_index =
        u8::try_from((header >> 10) & 3).map_err(|_| malformed(2, "invalid MPEG sample-rate index"))?;
    if frequency_index == 3 {
        return Err(malformed(2, "reserved MPEG sample-rate index"));
    }

    let lsf = u8::from(version_id != 3);
    let mpeg25 = u8::from(version_id == 0);
    let divisor = lsf + mpeg25;
    let base_rate = *SAMPLE_RATES
        .get(usize::from(frequency_index))
        .ok_or_else(|| malformed(2, "reserved MPEG sample-rate index"))?;
    let sample_rate = base_rate >> divisor;
    let sample_rate_index = frequency_index + 3 * divisor;
    let mode = u8::try_from((header >> 6) & 3).map_err(|_| malformed(3, "invalid MPEG channel mode"))?;
    let channels = if mode == 3 { 1 } else { 2 };
    let padding = u8::try_from((header >> 9) & 1).map_err(|_| malformed(2, "invalid MPEG padding bit"))?;

    let bitrate_table = if lsf == 0 { &BITRATES_MPEG1 } else { &BITRATES_LSF };
    let bitrate_row = bitrate_table
        .get(usize::from(layer - 1))
        .ok_or_else(|| malformed(1, "invalid MPEG layer"))?;
    let bitrate_kbps = bitrate_row
        .get(usize::from(bit_rate_index))
        .copied()
        .ok_or_else(|| malformed(2, "invalid MPEG bitrate index"))?;
    let (bit_rate, frame_size) = if bitrate_kbps == 0 {
        (None, None)
    } else {
        let bit_rate = u32::from(bitrate_kbps)
            .checked_mul(1000)
            .ok_or_else(|| malformed(2, "MPEG bitrate overflow"))?;
        let denominator = if layer == 3 {
            sample_rate
                .checked_shl(u32::from(lsf))
                .ok_or_else(|| malformed(2, "MPEG frame-size divisor overflow"))?
        } else {
            sample_rate
        };
        let scale = if layer == 1 { 12_u64 } else { 144_u64 };
        let numerator = u64::from(bit_rate)
            .checked_mul(scale)
            .ok_or_else(|| malformed(2, "MPEG frame-size arithmetic overflow"))?;
        let base_size = numerator / u64::from(denominator);
        let padded_size = if layer == 1 {
            base_size
                .checked_add(u64::from(padding))
                .and_then(|value| value.checked_mul(4))
        } else {
            base_size.checked_add(u64::from(padding))
        }
        .ok_or_else(|| malformed(2, "MPEG frame-size arithmetic overflow"))?;
        let frame_size =
            u32::try_from(padded_size).map_err(|_| malformed(2, "MPEG frame size is not representable"))?;
        (Some(bit_rate), Some(frame_size))
    };
    let samples_per_frame = match layer {
        1 => 384,
        2 => 1152,
        3 if lsf != 0 => 576,
        3 => 1152,
        _ => return Err(malformed(1, "invalid MPEG layer")),
    };

    Ok(MpegAudioHeader {
        version_id,
        layer,
        sample_rate_index,
        sample_rate,
        channels,
        bit_rate,
        frame_size,
        samples_per_frame,
    })
}

#[cfg(test)]
mod tests {
    use super::{MpegAudioHeader, parse};

    const MPEG1_STEREO: &[u8] = include_bytes!("../tests/fixtures/mp3/mp3_stereo.mp3");
    const MPEG2_MONO: &[u8] = include_bytes!("../tests/fixtures/mp3/mp3_mono_22050.mp3");

    fn header_at(bytes: &[u8], offset: usize) -> MpegAudioHeader {
        let rest = bytes.get(offset..).expect("FFprobe packet offset is in the fixture");
        parse(rest).expect("FFprobe packet begins with a valid MPEG audio header")
    }

    #[test]
    fn fixture_headers_match_reference_stream_and_first_packet_fields() {
        for (bytes, sample_rate, channels, bit_rate, frame_size) in [
            (MPEG1_STEREO, 44_100, 2, 64_000, 208),
            (MPEG2_MONO, 22_050, 1, 32_000, 104),
        ] {
            let offset = if sample_rate == 44_100 { 253 } else { 227 };
            let header = header_at(bytes, offset);
            assert_eq!(
                (header.sample_rate, header.channels, header.bit_rate, header.frame_size),
                (sample_rate, channels, Some(bit_rate), Some(frame_size))
            );
        }
    }

    #[test]
    fn truncated_and_mutated_headers_are_rejected() {
        // FFprobe's first packet position; scanning ID3 tag bytes can produce false sync words.
        let offset: usize = 253;
        let end = offset.checked_add(4).expect("fixture offset is bounded");
        let bytes = MPEG1_STEREO.get(offset..end).expect("four-byte header");
        for length in 0..4 {
            let short = bytes.get(..length).expect("valid header prefix");
            assert_eq!(
                parse(short).expect_err("truncated header").offset,
                u64::try_from(length).unwrap_or(u64::MAX)
            );
        }
        let header = u32::from_be_bytes(bytes.try_into().expect("header bytes"));
        for mutated in [
            header & 0x000f_ffff,
            (header & !(3 << 19)) | (1 << 19),
            header & !(3 << 17),
            (header & !(0xf << 12)) | (0xf << 12),
            (header & !(3 << 10)) | (3 << 10),
        ] {
            assert!(parse(&mutated.to_be_bytes()).is_err());
        }
        let free_format = header & !(0xf << 12);
        let free = parse(&free_format.to_be_bytes()).expect("free-format header is recognized");
        assert_eq!((free.bit_rate, free.frame_size), (None, None));
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = parse(&bytes);
        }
    }
}
