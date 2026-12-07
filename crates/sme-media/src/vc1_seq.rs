// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2011 Mashiat Sarker Shakkhar
// Copyright (c) 2006-2007 Konstantin Shishkov
// Partly based on vc9.c (c) 2005 Anonymous, Alex Beregszaszi, Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: ported VC-1 sequence headers, 2026-10-30.
// Derived from: ffmpeg/libavcodec/vc1.c @ 1041abdc962f

//! Reads VC-1 simple, main and advanced sequence-header metadata.

use crate::malformed::Malformed;
use crate::probe::Rational;

const MAX_EXTRADATA: usize = 1024 * 1024;
const PIXEL_ASPECT: [(u32, u32); 16] = [
    (0, 1),
    (1, 1),
    (12, 11),
    (10, 11),
    (16, 11),
    (40, 33),
    (24, 11),
    (20, 11),
    (32, 11),
    (80, 33),
    (18, 11),
    (15, 11),
    (64, 33),
    (160, 99),
    (0, 1),
    (0, 1),
];

/// VC-1 sequence properties; profile and optional fields use FFmpeg's numeric codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SequenceHeader {
    /// Profile code: 0 simple, 1 main, 2 complex, 3 advanced.
    pub profile: u8,
    /// Advanced profile level code.
    pub level: Option<u8>,
    /// Maximum coded dimensions for advanced profile, or sprite dimensions when signaled.
    pub width: Option<u32>,
    /// Maximum coded dimensions for advanced profile, or sprite dimensions when signaled.
    pub height: Option<u32>,
    /// Whether advanced profile signals interlaced coding.
    pub interlaced: Option<bool>,
    /// Pixel aspect ratio; absent when the stream leaves it unspecified.
    pub pixel_aspect_ratio: Option<Rational>,
    /// Color primaries code, when the decoder recognizes it.
    pub color_primaries: Option<u8>,
    /// Transfer characteristics code, when the decoder recognizes it.
    pub transfer_characteristics: Option<u8>,
    /// Matrix coefficients code, when the decoder recognizes it.
    pub matrix_coefficients: Option<u8>,
}

/// Parse a VC-1 sequence header, accepting an optional `00 00 01 0f` start code. Unsupported chroma, 4:1:1 and
/// progressive-segmented modes return `Malformed`; callers should fall back to FFmpeg for those streams.
pub fn parse(data: &[u8]) -> Result<SequenceHeader, Malformed> {
    if data.len() > MAX_EXTRADATA {
        return Err(Malformed::new(0, "VC-1 sequence header exceeds limit"));
    }
    let (data, base) = if data.starts_with(&[0, 0, 1, 0x0f]) {
        (data.get(4..).ok_or(Malformed::new(0, "invalid VC-1 start code"))?, 4)
    } else {
        (data, 0)
    };
    let mut bits = BitReader { data, bit: 0, base };
    let profile = u8::try_from(bits.read(2)?).map_err(|_| bits.bad("VC-1 profile out of range"))?;
    if profile == 3 {
        parse_advanced(&mut bits, profile)
    } else {
        parse_simple(&mut bits, profile)
    }
}

fn parse_simple(bits: &mut BitReader<'_>, profile: u8) -> Result<SequenceHeader, Malformed> {
    let y411 = bits.read(1)?;
    let sprite = bits.read(1)? != 0;
    if y411 != 0 {
        return Err(bits.bad("unsupported VC-1 4:1:1 chroma"));
    }
    bits.skip(3 + 5)?;
    bits.skip(3)?; // loop_filter, reserved res_x8, multires
    let fasttx = bits.read(1)? == 0;
    let fastuvmc = bits.read(1)? != 0;
    let extended_mv = bits.read(1)? != 0;
    if profile == 0 && (!fastuvmc || extended_mv) {
        return Err(bits.bad("invalid VC-1 simple profile motion flags"));
    }
    bits.skip(2 + 1)?; // dquant, vstransform
    if bits.read(1)? != 0 {
        return Err(bits.bad("reserved VC-1 transform table is set"));
    }
    bits.skip(1 + 1 + 1 + 3 + 2 + 1)?;
    if sprite {
        let width = u32::try_from(bits.read(11)?).map_err(|_| bits.bad("VC-1 width out of range"))?;
        let height = u32::try_from(bits.read(11)?).map_err(|_| bits.bad("VC-1 height out of range"))?;
        bits.skip(5 + 1)?;
        if bits.read(1)? != 0 {
            return Err(bits.bad("unsupported VC-1 sprite feature"));
        }
        bits.skip(3)?;
        if fasttx {
            bits.skip(16)?;
        }
        if width == 0 || height == 0 {
            return Err(bits.bad("zero VC-1 sprite dimensions"));
        }
        return Ok(empty(profile, Some(width), Some(height)));
    }
    bits.read(1)?;
    if fasttx {
        bits.skip(16)?;
    }
    Ok(empty(profile, None, None))
}

fn parse_advanced(bits: &mut BitReader<'_>, profile: u8) -> Result<SequenceHeader, Malformed> {
    let level = u8::try_from(bits.read(3)?).map_err(|_| bits.bad("VC-1 level out of range"))?;
    if bits.read(2)? != 1 {
        return Err(bits.bad("unsupported VC-1 chroma format"));
    }
    bits.skip(3 + 5 + 1)?;
    let width = u32::try_from((bits.read(12)? + 1) * 2).map_err(|_| bits.bad("VC-1 width out of range"))?;
    let height = u32::try_from((bits.read(12)? + 1) * 2).map_err(|_| bits.bad("VC-1 height out of range"))?;
    bits.read(1)?;
    let interlaced = bits.read(1)? != 0;
    bits.skip(1)?;
    bits.read(1)?;
    bits.skip(1)?;
    if bits.read(1)? != 0 {
        return Err(bits.bad("unsupported VC-1 progressive segmented frame mode"));
    }
    let mut display = (width, height);
    let has_display = bits.read(1)? != 0;
    if has_display {
        display = (
            u32::try_from(bits.read(14)? + 1).map_err(|_| bits.bad("VC-1 display width out of range"))?,
            u32::try_from(bits.read(14)? + 1).map_err(|_| bits.bad("VC-1 display height out of range"))?,
        );
    }
    let pixel_aspect_ratio = if has_display {
        let code = if bits.read(1)? != 0 {
            usize::try_from(bits.read(4)?).map_err(|_| bits.bad("VC-1 aspect code out of range"))?
        } else {
            0
        };
        let (num, den) = match code {
            15 => (bits.read(8)? + 1, bits.read(8)? + 1),
            0 | 14 => (0, 0),
            _ => PIXEL_ASPECT
                .get(code)
                .copied()
                .map_or((0, 0), |p| (u64::from(p.0), u64::from(p.1))),
        };
        if num != 0 && den != 0 {
            Some(crate::frame_rate::reduce(num, den, crate::frame_rate::MP4_MAX))
        } else if display.0 != 0 && display.1 != 0 {
            Some(crate::frame_rate::reduce(
                u64::from(height) * u64::from(display.0),
                u64::from(width) * u64::from(display.1),
                1 << 30,
            ))
        } else {
            None
        }
    } else {
        None
    };
    if has_display {
        skip_framerate(bits)?;
    }
    let (color_primaries, transfer_characteristics, matrix_coefficients) = if bits.read(1)? != 0 {
        let p = u8::try_from(bits.read(8)?).map_err(|_| bits.bad("VC-1 color primaries out of range"))?;
        let t = u8::try_from(bits.read(8)?).map_err(|_| bits.bad("VC-1 transfer characteristics out of range"))?;
        let m = u8::try_from(bits.read(8)?).map_err(|_| bits.bad("VC-1 matrix coefficients out of range"))?;
        (
            matches!(p, 1 | 5 | 6).then_some(p),
            matches!(t, 1 | 7).then_some(t),
            matches!(m, 1 | 6 | 7).then_some(m),
        )
    } else {
        (None, None, None)
    };
    if bits.read(1)? != 0 {
        let buckets = bits.read(5)?;
        bits.skip(8)?;
        for _ in 0..buckets {
            bits.skip(32)?;
        }
    }
    Ok(SequenceHeader {
        profile,
        level: Some(level),
        width: Some(width),
        height: Some(height),
        interlaced: Some(interlaced),
        pixel_aspect_ratio,
        color_primaries,
        transfer_characteristics,
        matrix_coefficients,
    })
}

fn skip_framerate(bits: &mut BitReader<'_>) -> Result<(), Malformed> {
    if bits.read(1)? == 0 {
        return Ok(());
    }
    if bits.read(1)? != 0 {
        bits.skip(16)?;
    } else {
        bits.skip(8 + 4)?;
    }
    Ok(())
}

fn empty(profile: u8, width: Option<u32>, height: Option<u32>) -> SequenceHeader {
    SequenceHeader {
        profile,
        level: None,
        width,
        height,
        interlaced: None,
        pixel_aspect_ratio: None,
        color_primaries: None,
        transfer_characteristics: None,
        matrix_coefficients: None,
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    bit: usize,
    base: usize,
}

impl BitReader<'_> {
    fn read(&mut self, count: usize) -> Result<u64, Malformed> {
        let end = self
            .bit
            .checked_add(count)
            .ok_or_else(|| self.bad("VC-1 bit offset overflow"))?;
        if end > self.data.len().saturating_mul(8) || count > 64 {
            return Err(self.bad("truncated VC-1 sequence header"));
        }
        let mut value = 0u64;
        for position in self.bit..end {
            let byte = *self
                .data
                .get(position / 8)
                .ok_or_else(|| self.bad("truncated VC-1 sequence header"))?;
            value = (value << 1) | u64::from((byte >> (7 - position % 8)) & 1);
        }
        self.bit = end;
        Ok(value)
    }

    fn skip(&mut self, count: usize) -> Result<(), Malformed> {
        self.read(count).map(|_| ())
    }

    fn bad(&self, reason: &'static str) -> Malformed {
        Malformed::new(
            u64::try_from(self.base.saturating_add(self.bit / 8)).unwrap_or(u64::MAX),
            reason,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Bits(Vec<bool>);

    impl Bits {
        fn put(&mut self, value: u64, count: usize) {
            for shift in (0..count).rev() {
                self.0.push(((value >> shift) & 1) != 0);
            }
        }

        fn bytes(self) -> Vec<u8> {
            let mut bytes = vec![0; self.0.len().div_ceil(8)];
            for (index, bit) in self.0.into_iter().enumerate() {
                if bit {
                    if let Some(byte) = bytes.get_mut(index / 8) {
                        *byte |= 1 << (7 - index % 8);
                    }
                }
            }
            bytes
        }
    }

    #[test]
    fn advanced_header_reports_dimensions_sar_and_recognized_color_codes() {
        let mut b = Bits::default();
        b.put(3, 2); // advanced profile
        b.put(2, 3); // level
        b.put(1, 2); // 4:2:0
        b.put(0, 3 + 5 + 1);
        b.put(319, 12); // 640 coded width
        b.put(179, 12); // 360 coded height
        b.put(0, 1); // broadcast
        b.put(1, 1); // interlace
        b.put(0, 1 + 1 + 1 + 1); // tfcntr, finterp, reserved, psf
        b.put(1, 1); // display info
        b.put(639, 14);
        b.put(359, 14);
        b.put(1, 1); // aspect ratio present
        b.put(15, 4); // extended SAR
        b.put(3, 8);
        b.put(2, 8); // SAR = 4:3
        b.put(0, 1); // no frame rate
        b.put(1, 1); // color description
        b.put(1, 8);
        b.put(7, 8);
        b.put(6, 8);
        b.put(0, 1); // no HRD
        let mut bytes = vec![0, 0, 1, 0x0f];
        bytes.extend(b.bytes());

        let header = parse(&bytes).expect("complete hand-built header");
        assert_eq!(header.profile, 3);
        assert_eq!(header.level, Some(2));
        assert_eq!((header.width, header.height), (Some(640), Some(360)));
        assert_eq!(header.interlaced, Some(true));
        assert_eq!(header.pixel_aspect_ratio, Some(Rational { num: 4, den: 3 }));
        assert_eq!(
            (
                header.color_primaries,
                header.transfer_characteristics,
                header.matrix_coefficients
            ),
            (Some(1), Some(7), Some(6))
        );
    }

    #[test]
    fn main_profile_header_has_no_advanced_fields() {
        let mut b = Bits::default();
        b.put(1, 2); // main
        b.put(0, 1 + 1); // reserved, no sprite
        b.put(0, 3 + 5 + 1 + 1 + 1);
        b.put(1, 1); // res_fasttx
        b.put(1, 1); // fastuvmc
        b.put(0, 1); // extended_mv
        b.put(0, 2 + 1 + 1 + 1 + 1 + 1 + 3 + 2 + 1);
        b.put(0, 1); // res_rtm_flag
        let header = parse(&b.bytes()).expect("complete main header");
        assert_eq!(header.profile, 1);
        assert_eq!(header.level, None);
        assert_eq!(header.width, None);
        assert_eq!(header.interlaced, None);
    }

    #[test]
    fn truncated_advanced_header_is_an_error() {
        let error = parse(&[0b1101_0010]).expect_err("truncated sequence must fail");
        assert!(error.reason.contains("truncated VC-1"));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_extradata_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
            let _ = parse(&data);
        }
    }
}
