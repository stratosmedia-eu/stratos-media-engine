// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001 Fabrice Bellard
// Copyright (c) 2002-2013 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2000,2001 Fabrice Bellard
// Copyright (c) 2002-2004 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: safe MPEG sequence header parser, 2026-10-26.
// Derived from: ffmpeg/libavcodec/mpeg12dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpeg12data.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpeg12framerate.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/profiles.c @ 1041abdc962f

//! MPEG-1/2 sequence header fields for dimensions, aspect, rate and profile metadata.

use crate::malformed::{Malformed, Result};
use crate::probe::Rational;

const SEQUENCE_CODE: u8 = 0xb3;
const EXTENSION_CODE: u8 = 0xb5;
const MAX_SCAN_BYTES: usize = 64 * 1024;
/// Base sequence fields plus two optional 64-byte matrices.
const MAX_HEADER_BYTES: usize = 140;
const FRAME_RATES: [Rational; 16] = [
    Rational { num: 0, den: 0 },
    Rational {
        num: 24_000,
        den: 1_001,
    },
    Rational { num: 24, den: 1 },
    Rational { num: 25, den: 1 },
    Rational {
        num: 30_000,
        den: 1_001,
    },
    Rational { num: 30, den: 1 },
    Rational { num: 50, den: 1 },
    Rational {
        num: 60_000,
        den: 1_001,
    },
    Rational { num: 60, den: 1 },
    Rational { num: 15, den: 1 },
    Rational { num: 5, den: 1 },
    Rational { num: 10, den: 1 },
    Rational { num: 12, den: 1 },
    Rational { num: 15, den: 1 },
    Rational { num: 0, den: 0 },
    Rational { num: 0, den: 0 },
];
const DISPLAY_ASPECTS: [Rational; 16] = [
    Rational { num: 0, den: 1 },
    Rational { num: 1, den: 1 },
    Rational { num: 4, den: 3 },
    Rational { num: 16, den: 9 },
    Rational { num: 221, den: 100 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
    Rational { num: 0, den: 1 },
];

/// Fields set by the MPEG sequence header and its MPEG-2 sequence extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mpeg2Sequence {
    /// Extended horizontal size.
    pub width: u16,
    /// Extended vertical size.
    pub height: u16,
    /// Four-bit MPEG aspect ratio code.
    pub aspect_ratio_code: u8,
    /// Sample aspect ratio derived from the MPEG-2 display ratio and dimensions.
    pub sample_aspect_ratio: Rational,
    /// Display aspect ratio table value, when defined.
    pub display_aspect_ratio: Option<Rational>,
    /// Original four-bit sequence frame-rate code.
    pub frame_rate_code: u8,
    /// Frame rate set by the decoder from the code and extension numerator/denominator.
    pub frame_rate: Rational,
    /// Sequence bit rate in bits per second, including its extension.
    pub bit_rate: u64,
    /// VBV buffer size in bits, including the sequence extension.
    pub vbv_buffer_size: u64,
    /// MPEG-2 sequence low-delay flag.
    pub low_delay: bool,
    /// MPEG-2 profile code, absent for MPEG-1 sequence headers.
    pub profile_code: Option<u8>,
    /// MPEG-2 level code, absent for MPEG-1 sequence headers.
    pub level: Option<u8>,
    /// Chroma format: 1 = 4:2:0, 2 = 4:2:2, 3 = 4:4:4.
    pub chroma_format: u8,
    /// Progressive-sequence flag; MPEG-1 defaults to true in FFmpeg.
    pub progressive_sequence: bool,
}

impl Mpeg2Sequence {
    /// FFmpeg profile name from profiles.c.
    pub fn profile_name(&self) -> Option<&'static str> {
        match self.profile_code? {
            1 => Some("High"),
            2 => Some("Spatially Scalable"),
            3 => Some("SNR Scalable"),
            4 => Some("Main"),
            5 => Some("Simple"),
            7 => Some("4:2:2"),
            _ => None,
        }
    }
}

/// Parses the first MPEG sequence header in an elementary stream or a small media fixture.
pub fn parse(data: &[u8]) -> Result<Mpeg2Sequence> {
    let scan_end = data.len().min(MAX_SCAN_BYTES);
    let start =
        find_start_code(data, 0, scan_end, SEQUENCE_CODE).ok_or(Malformed::new(0, "MPEG sequence header not found"))?;
    let payload = start
        .checked_add(4)
        .ok_or(Malformed::new(0, "MPEG header offset overflow"))?;
    let payload_end = payload.saturating_add(MAX_HEADER_BYTES).min(scan_end);
    let mut bits = BitReader::new(data, payload, payload_end)?;
    let base_width = bits.read(12)?;
    let base_height = bits.read(12)?;
    if base_width == 0 || base_height == 0 {
        return Err(Malformed::new(bits.offset(), "zero MPEG sequence dimensions").into());
    }
    let aspect_ratio_code =
        u8::try_from(bits.read(4)?).map_err(|_| Malformed::new(bits.offset(), "invalid MPEG aspect code"))?;
    if aspect_ratio_code == 0 {
        return Err(Malformed::new(bits.offset(), "invalid MPEG aspect code").into());
    }
    let frame_rate_code =
        u8::try_from(bits.read(4)?).map_err(|_| Malformed::new(bits.offset(), "invalid MPEG frame-rate code"))?;
    let effective_code = if frame_rate_code == 0 || frame_rate_code > 13 {
        1
    } else {
        frame_rate_code
    };
    let base_rate = *FRAME_RATES
        .get(usize::from(effective_code))
        .ok_or(Malformed::new(bits.offset(), "invalid MPEG frame-rate code"))?;
    let base_bit_rate = u64::from(bits.read(18)?)
        .checked_mul(400)
        .ok_or(Malformed::new(bits.offset(), "MPEG bit-rate overflow"))?;
    if bits.read(1)? != 1 {
        return Err(Malformed::new(bits.offset(), "invalid MPEG sequence marker").into());
    }
    let vbv_buffer_size = u64::from(bits.read(10)?) * 16 * 1024;
    bits.skip(1)?;
    if bits.read(1)? != 0 {
        bits.skip(512)?;
    }
    if bits.read(1)? != 0 {
        bits.skip(512)?;
    }
    let header_end = bits.position;
    // `show_bits(gb, 23) != 0`: the next start code's zero prefix must follow, else "sequence header damaged".
    if bits.read(23).is_ok_and(|next| next != 0) {
        return Err(Malformed::new(bits.offset(), "MPEG sequence header damaged").into());
    }
    let extension_search = payload
        .checked_add(header_end / 8)
        .ok_or(Malformed::new(bits.offset(), "MPEG header offset overflow"))?;
    let mut result = Mpeg2Sequence {
        width: u16::try_from(base_width).map_err(|_| Malformed::new(bits.offset(), "MPEG width overflow"))?,
        height: u16::try_from(base_height).map_err(|_| Malformed::new(bits.offset(), "MPEG height overflow"))?,
        aspect_ratio_code,
        sample_aspect_ratio: Rational { num: 0, den: 1 },
        display_aspect_ratio: DISPLAY_ASPECTS
            .get(usize::from(aspect_ratio_code))
            .copied()
            .filter(|ratio| ratio.num != 0),
        frame_rate_code,
        frame_rate: base_rate,
        bit_rate: base_bit_rate,
        vbv_buffer_size,
        low_delay: false,
        profile_code: None,
        level: None,
        chroma_format: 1,
        progressive_sequence: true,
    };
    if let Some(extension) = find_sequence_extension(data, extension_search, scan_end) {
        parse_extension(data, extension, scan_end, base_rate, &mut result)?;
    }
    if let Some(display) = result.display_aspect_ratio {
        result.sample_aspect_ratio = reduce(
            display
                .num
                .checked_mul(u64::from(result.height))
                .ok_or(Malformed::new(0, "MPEG aspect overflow"))?,
            display
                .den
                .checked_mul(u64::from(result.width))
                .ok_or(Malformed::new(0, "MPEG aspect overflow"))?,
        )?;
    }
    Ok(result)
}

fn parse_extension(
    data: &[u8],
    start: usize,
    end: usize,
    base_rate: Rational,
    result: &mut Mpeg2Sequence,
) -> Result<()> {
    let payload = start
        .checked_add(4)
        .ok_or(Malformed::new(0, "MPEG extension offset overflow"))?;
    let extension_end = payload.saturating_add(6).min(end);
    let mut bits = BitReader::new(data, payload, extension_end)?;
    if bits.read(4)? != 1 {
        return Err(Malformed::new(bits.offset(), "not an MPEG sequence extension").into());
    }
    bits.skip(1)?;
    let profile = u8::try_from(bits.read(3)?).map_err(|_| Malformed::new(bits.offset(), "invalid MPEG profile"))?;
    let level = u8::try_from(bits.read(4)?).map_err(|_| Malformed::new(bits.offset(), "invalid MPEG level"))?;
    let progressive = bits.read(1)? != 0;
    let chroma =
        u8::try_from(bits.read(2)?).map_err(|_| Malformed::new(bits.offset(), "invalid MPEG chroma format"))?;
    if chroma == 0 {
        return Err(Malformed::new(bits.offset(), "invalid MPEG chroma format").into());
    }
    let width = u32::from(result.width) | (bits.read(2)? << 12);
    let height = u32::from(result.height) | (bits.read(2)? << 12);
    let bit_rate_ext = u64::from(bits.read(12)?);
    if bits.read(1)? != 1 {
        return Err(Malformed::new(bits.offset(), "invalid MPEG extension marker").into());
    }
    result.vbv_buffer_size += u64::from(bits.read(8)?) * 16 * 1024 * 1024;
    result.low_delay = bits.read(1)? != 0;
    let rate_num = u64::from(bits.read(2)? + 1);
    let rate_den = u64::from(bits.read(5)? + 1);
    result.width = u16::try_from(width).map_err(|_| Malformed::new(bits.offset(), "MPEG width overflow"))?;
    result.height = u16::try_from(height).map_err(|_| Malformed::new(bits.offset(), "MPEG height overflow"))?;
    result.profile_code = Some(profile);
    result.level = Some(level);
    result.chroma_format = chroma;
    result.progressive_sequence = progressive;
    result.frame_rate = reduce(
        base_rate
            .num
            .checked_mul(rate_num)
            .ok_or(Malformed::new(bits.offset(), "MPEG frame-rate overflow"))?,
        base_rate
            .den
            .checked_mul(rate_den)
            .ok_or(Malformed::new(bits.offset(), "MPEG frame-rate overflow"))?,
    )?;
    let rate_extension = bit_rate_ext
        .checked_shl(18)
        .and_then(|value| value.checked_mul(400))
        .ok_or(Malformed::new(bits.offset(), "MPEG bit-rate overflow"))?;
    result.bit_rate = result
        .bit_rate
        .checked_add(rate_extension)
        .ok_or(Malformed::new(bits.offset(), "MPEG bit-rate overflow"))?;
    Ok(())
}

fn find_sequence_extension(data: &[u8], start: usize, end: usize) -> Option<usize> {
    let mut cursor = start;
    while let Some((at, code)) = next_start_code(data, cursor, end) {
        match code {
            EXTENSION_CODE => {
                if data.get(at.checked_add(4)?).copied()? >> 4 == 1 {
                    return Some(at);
                }
            }
            SEQUENCE_CODE | 0x00 | 0x01..=0xaf => return None,
            _ => {}
        }
        cursor = at.checked_add(4)?;
    }
    None
}

fn find_start_code(data: &[u8], start: usize, end: usize, wanted: u8) -> Option<usize> {
    let mut cursor = start;
    while let Some((at, code)) = next_start_code(data, cursor, end) {
        if code == wanted {
            return Some(at);
        }
        cursor = at.checked_add(4)?;
    }
    None
}

pub(crate) fn next_start_code(data: &[u8], start: usize, end: usize) -> Option<(usize, u8)> {
    let scan = data.get(start..end.min(data.len()))?;
    let rel = scan.windows(4).position(|bytes| bytes.get(..3) == Some(&[0, 0, 1]))?;
    let at = start.checked_add(rel)?;
    Some((at, *data.get(at.checked_add(3)?)?))
}

fn reduce(num: u64, den: u64) -> Result<Rational> {
    if den == 0 {
        return Err(Malformed::new(0, "zero MPEG rational denominator").into());
    }
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let divisor = a.max(1);
    Ok(Rational {
        num: num / divisor,
        den: den / divisor,
    })
}

struct BitReader<'a> {
    data: &'a [u8],
    start: usize,
    end: usize,
    position: usize,
}
impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], start: usize, end: usize) -> Result<Self> {
        if start > end || end > data.len() {
            return Err(Malformed::new(u64::try_from(start).unwrap_or(u64::MAX), "truncated MPEG header").into());
        }
        Ok(Self {
            data,
            start,
            end,
            position: 0,
        })
    }
    fn read(&mut self, width: usize) -> Result<u32> {
        if width > 32
            || self
                .position
                .checked_add(width)
                .is_none_or(|next| next > self.end.saturating_sub(self.start).saturating_mul(8))
        {
            return Err(Malformed::new(self.offset(), "truncated MPEG header").into());
        }
        let mut value = 0_u32;
        for _ in 0..width {
            let at = self.start + self.position / 8;
            let byte = self
                .data
                .get(at)
                .copied()
                .ok_or(Malformed::new(self.offset(), "truncated MPEG header"))?;
            value = (value << 1) | u32::from((byte >> (7 - self.position % 8)) & 1);
            self.position += 1;
        }
        Ok(value)
    }
    fn skip(&mut self, width: usize) -> Result<()> {
        self.read(width).map(|_| ())
    }
    fn offset(&self) -> u64 {
        u64::try_from(self.start.saturating_add(self.position / 8)).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MPEG2_MKV: &[u8] = include_bytes!("../tests/fixtures/mpeg2_aac.mkv");
    const MPEG2_TS: &[u8] = include_bytes!("../tests/fixtures/mpeg2_aac.ts");

    #[test]
    fn matroska_fields_match_ffprobe_golden() {
        let seq = parse(MPEG2_MKV).expect("sequence headers are present");
        assert_eq!((seq.width, seq.height), (64, 36));
        assert_eq!(seq.aspect_ratio_code, 3);
        assert_eq!(seq.sample_aspect_ratio, Rational { num: 1, den: 1 });
        assert_eq!(seq.display_aspect_ratio, Some(Rational { num: 16, den: 9 }));
        assert_eq!(seq.frame_rate, Rational { num: 10, den: 1 });
        assert_eq!(seq.profile_name(), Some("Main"));
        assert_eq!(seq.level, Some(8));
        assert_eq!(seq.chroma_format, 1);
        assert!(seq.progressive_sequence);
    }

    #[test]
    fn ts_header_rate_is_separate_from_transport_r_frame_rate() {
        let seq = parse(MPEG2_TS).expect("sequence headers are present");
        assert_eq!(seq.frame_rate, Rational { num: 10, den: 1 });
    }

    #[test]
    fn rejects_missing_truncated_and_mutated_headers() {
        assert!(parse(&[]).is_err());
        assert!(parse(&MPEG2_MKV[..100]).is_err());
        let mut mutated = MPEG2_MKV.to_vec();
        let start = find_start_code(MPEG2_MKV, 0, MPEG2_MKV.len(), SEQUENCE_CODE).expect("sequence header exists");
        if let Some(byte) = mutated.get_mut(start + 3) {
            *byte = 0;
        }
        assert!(parse(&mutated).is_err());
    }

    #[test]
    fn a_header_not_followed_by_a_start_code_prefix_is_damaged() {
        // 64x36, aspect 1, frame-rate code 3, bit rate 400, marker, no matrices; then 23 bits that must be zero.
        let header = [0x00, 0x00, 0x01, 0xb3, 0x04, 0x00, 0x24, 0x13, 0x00, 0x00, 0x60, 0x00];
        let mut good = header.to_vec();
        good.extend_from_slice(&[0x00, 0x00, 0x01, 0xb8]);
        assert!(parse(&good).is_ok());
        let mut damaged = header.to_vec();
        damaged.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        assert!(parse(&damaged).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..1024)) {
            let _ = parse(&data);
        }
    }
}
