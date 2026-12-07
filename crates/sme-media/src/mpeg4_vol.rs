// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001-2003 Michael Niedermayer, Fabrice Bellard
// Copyright (c) 2000,2001 Fabrice Bellard
// Copyright (c) 2002-2010 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: ported MPEG-4 Part 2 VOL fields, 2026-10-29.
// Derived from: ffmpeg/libavcodec/mpeg4videodec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h263data.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/profiles.c @ 1041abdc962f

//! Reads MPEG-4 Part 2 visual-object-sequence and rectangular VOL header fields.

use crate::malformed::Malformed;

const MAX_EXTRADATA: usize = 1024 * 1024;

/// A pixel-aspect ratio parsed from a VOL header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ratio {
    /// Numerator.
    pub numerator: u32,
    /// Positive denominator.
    pub denominator: u32,
}

/// Profile, timing and picture dimensions read from MPEG-4 Part 2 headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolHeader {
    /// `video_object_type_indication` (1 simple, 17 advanced simple).
    pub vo_type: u8,
    /// The VOL carries `vol_control_parameters`, which is where `low_delay` is stated.
    pub vol_control_parameters: bool,
    /// FFmpeg profile code from the visual object sequence, when present.
    pub profile: Option<u8>,
    /// FFmpeg level code from the visual object sequence, when present; Simple Profile level 8 maps to 0.
    pub level: Option<u8>,
    /// Pixel aspect ratio, or `None` for reserved aspect-ratio codes.
    pub pixel_aspect_ratio: Option<Ratio>,
    /// VOL low-delay signal, when signaled or inferred by FFmpeg's simple-profile rule.
    pub low_delay: Option<bool>,
    /// Shape code from the VOL header.
    pub shape: u8,
    /// Time-increment resolution (frames per time unit numerator).
    pub time_increment_resolution: u16,
    /// Rectangular VOL width, when shape is rectangular.
    pub width: Option<u16>,
    /// Rectangular VOL height, when shape is rectangular.
    pub height: Option<u16>,
    /// Whether the VOL marks the sequence interlaced.
    pub interlaced: Option<bool>,
    /// `quarter_sample` (quarter-pel motion compensation), which only a VOL with a version identifier other than 1 states;
    /// `false` for a non-rectangular shape, where the header is not read this far.
    pub quarter_sample: bool,
}

/// `ffprobe`'s `profile` for a visual object sequence profile code (`ff_mpeg4_video_profiles`, profiles.c, spelling as there).
pub fn profile_name(profile: u8) -> Option<&'static str> {
    Some(match profile {
        0 => "Simple Profile",
        1 => "Simple Scalable Profile",
        2 => "Core Profile",
        3 => "Main Profile",
        4 => "N-bit Profile",
        5 => "Scalable Texture Profile",
        6 => "Simple Face Animation Profile",
        7 => "Basic Animated Texture Profile",
        8 => "Hybrid Profile",
        9 => "Advanced Real Time Simple Profile",
        10 => "Code Scalable Profile",
        11 => "Advanced Coding Profile",
        12 => "Advanced Core Profile",
        13 => "Advanced Scalable Texture Profile",
        14 => "Simple Studio Profile",
        15 => "Advanced Simple Profile",
        _ => return None,
    })
}

/// Parse the first visual-object-sequence profile and first VOL header in MPEG-4 extradata.
pub fn parse(data: &[u8]) -> Result<VolHeader, Malformed> {
    if data.len() > MAX_EXTRADATA {
        return Err(Malformed::new(0, "MPEG-4 VOL extradata exceeds limit"));
    }
    let mut profile_level = None;
    let mut vol_payload = None;
    let mut position = 0usize;
    while position.checked_add(4).is_some_and(|end| end <= data.len()) {
        let marker = data.get(position..position + 3);
        if marker == Some(&[0, 0, 1]) {
            let code = *data.get(position + 3).ok_or(Malformed::new(
                u64::try_from(position).unwrap_or(u64::MAX),
                "truncated MPEG-4 start code",
            ))?;
            let payload_start = position
                .checked_add(4)
                .ok_or(Malformed::new(0, "MPEG-4 start-code offset overflow"))?;
            if code == 0xb0 && profile_level.is_none() {
                let raw = *data.get(payload_start).ok_or(Malformed::new(
                    u64::try_from(payload_start).unwrap_or(u64::MAX),
                    "truncated MPEG-4 profile and level",
                ))?;
                let profile = raw >> 4;
                let mut level = raw & 0x0f;
                if profile == 0 && level == 8 {
                    level = 0;
                }
                profile_level = Some((profile, level));
            } else if (0x20..=0x2f).contains(&code) && vol_payload.is_none() {
                let end = find_next_start_code(data, payload_start).unwrap_or(data.len());
                vol_payload = Some((
                    payload_start,
                    data.get(payload_start..end).ok_or(Malformed::new(
                        u64::try_from(payload_start).unwrap_or(u64::MAX),
                        "invalid MPEG-4 VOL bounds",
                    ))?,
                ));
            }
            position = payload_start;
        } else {
            position = position
                .checked_add(1)
                .ok_or(Malformed::new(0, "MPEG-4 scan offset overflow"))?;
        }
    }
    let (offset, bytes) = vol_payload.ok_or(Malformed::new(0, "MPEG-4 VOL header not found"))?;
    let mut bits = BitReader::new(bytes, offset);
    let _random_access = bits.read(1)?;
    let vo_type = bits.read(8)?;
    // Studio profiles (`SIMPLE_STUDIO_VO_TYPE` 14, `CORE_STUDIO_VO_TYPE` 15) continue in
    // `decode_studio_vol_header` with a different layout; not modelled, so the caller falls back.
    if matches!(vo_type, 14 | 15) {
        return Err(Malformed::new(bits.offset(), "MPEG-4 studio profile VOL not supported"));
    }
    let has_identifier = bits.read(1)? != 0;
    let version = if has_identifier {
        let version = bits.read(4)?;
        bits.read(3)?;
        version
    } else {
        1
    };
    let aspect_code = bits.read(4)?;
    let pixel_aspect_ratio = match aspect_code {
        1 => Some(Ratio {
            numerator: 1,
            denominator: 1,
        }),
        2 => Some(Ratio {
            numerator: 12,
            denominator: 11,
        }),
        3 => Some(Ratio {
            numerator: 10,
            denominator: 11,
        }),
        4 => Some(Ratio {
            numerator: 16,
            denominator: 11,
        }),
        5 => Some(Ratio {
            numerator: 40,
            denominator: 33,
        }),
        15 => {
            let numerator = bits.read(8)?;
            let denominator = bits.read(8)?;
            if numerator == 0 || denominator == 0 {
                return Err(Malformed::new(
                    bits.offset(),
                    "invalid MPEG-4 extended pixel aspect ratio",
                ));
            }
            Some(Ratio { numerator, denominator })
        }
        _ => None,
    };
    let vol_control_parameters = bits.read(1)? != 0;
    let low_delay = if vol_control_parameters {
        let chroma_format = bits.read(2)?;
        if chroma_format != 1 {
            return Err(Malformed::new(bits.offset(), "unsupported MPEG-4 VOL chroma format"));
        }
        let low_delay = Some(bits.read(1)? != 0);
        if bits.read(1)? != 0 {
            for (length, name) in [
                (15, "bitrate"),
                (1, "bitrate marker"),
                (15, "bitrate"),
                (1, "bitrate marker"),
                (15, "VBV buffer"),
                (1, "VBV marker"),
                (3, "VBV buffer"),
                (11, "VBV occupancy"),
                (1, "VBV marker"),
                (15, "VBV occupancy"),
                (1, "VBV marker"),
            ] {
                let value = bits.read(length)?;
                if name.contains("marker") && value != 1 {
                    return Err(Malformed::new(bits.offset(), "invalid MPEG-4 VOL marker bit"));
                }
            }
        }
        low_delay
    } else {
        Some(matches!(vo_type, 1 | 17))
    };
    let shape = u8::try_from(bits.read(2)?).map_err(|_| Malformed::new(bits.offset(), "MPEG-4 shape out of range"))?;
    if shape == 3 && version != 1 {
        // GRAY_SHAPE from version 2 on carries `video_object_layer_shape_extension`.
        bits.read(4)?;
    }
    bits.marker()?;
    let time_increment_resolution = u16::try_from(bits.read(16)?)
        .map_err(|_| Malformed::new(bits.offset(), "MPEG-4 time-increment resolution out of range"))?;
    if time_increment_resolution == 0 {
        return Err(Malformed::new(bits.offset(), "zero MPEG-4 time-increment resolution"));
    }
    bits.marker()?;
    let fixed_rate = bits.read(1)? != 0;
    if fixed_rate {
        let width = (u16::BITS - (time_increment_resolution - 1).leading_zeros()).max(1);
        bits.read(width)?;
    }
    let (width, height, interlaced) = if shape == 0 {
        bits.marker()?;
        let width =
            u16::try_from(bits.read(13)?).map_err(|_| Malformed::new(bits.offset(), "MPEG-4 width out of range"))?;
        bits.marker()?;
        let height =
            u16::try_from(bits.read(13)?).map_err(|_| Malformed::new(bits.offset(), "MPEG-4 height out of range"))?;
        bits.marker()?;
        let interlaced = bits.read(1)? != 0;
        if width == 0 || height == 0 {
            return Err(Malformed::new(bits.offset(), "zero MPEG-4 VOL dimensions"));
        }
        (Some(width), Some(height), Some(interlaced))
    } else {
        (None, None, None)
    };
    let quarter_sample = if shape == 0 {
        quarter_sample(&mut bits, version)?
    } else {
        false
    };
    let (profile, level) = profile_level.map_or((None, None), |(profile, level)| (Some(profile), Some(level)));
    Ok(VolHeader {
        vo_type: u8::try_from(vo_type).map_err(|_| Malformed::new(0, "MPEG-4 object type out of range"))?,
        vol_control_parameters,
        profile,
        level,
        pixel_aspect_ratio,
        low_delay,
        shape,
        time_increment_resolution,
        width,
        height,
        interlaced,
        quarter_sample,
    })
}

/// The rest of a rectangular VOL up to `quarter_sample` (`decode_vol_header`, mpeg4videodec.c:2763 to 2876): OBMC disable,
/// sprite usage, the optional N-bit precision, and the quantisation type with its custom matrices. Static sprites and N-bit
/// video are not modelled and are errors, so the caller falls back; so is a header with fewer than 4 bits left.
fn quarter_sample(bits: &mut BitReader<'_>, version: u32) -> Result<bool, Malformed> {
    bits.read(1)?; // obmc_disable
    let sprite_usage = bits.read(if version == 1 { 1 } else { 2 })?;
    match sprite_usage {
        0 => {}
        2 => {
            // GMC sprite: warping points (at most 3), accuracy, brightness change.
            if bits.read(6)? > 3 {
                return Err(Malformed::new(bits.offset(), "too many MPEG-4 sprite warping points"));
            }
            bits.read(3)?;
        }
        _ => return Err(Malformed::new(bits.offset(), "MPEG-4 static sprites are not supported")),
    }
    if bits.read(1)? != 0 {
        return Err(Malformed::new(bits.offset(), "MPEG-4 N-bit video is not supported"));
    }
    if bits.read(1)? != 0 {
        // vol_quant_type: an optional intra and an optional non-intra matrix, each up to 64 bytes ended by a zero.
        for _ in 0..2 {
            if bits.read(1)? != 0 {
                for _ in 0..64 {
                    if bits.read(8)? == 0 {
                        break;
                    }
                }
            }
        }
    }
    let quarter_sample = if version != 1 { bits.read(1)? != 0 } else { false };
    if bits.remaining() < 4 {
        return Err(Malformed::new(bits.offset(), "MPEG-4 VOL header truncated"));
    }
    Ok(quarter_sample)
}

fn find_next_start_code(data: &[u8], start: usize) -> Option<usize> {
    let tail = data.get(start..)?;
    tail.windows(3)
        .position(|window| window == [0, 0, 1])?
        .checked_add(start)
}

struct BitReader<'a> {
    bytes: &'a [u8],
    bit: usize,
    base: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8], base: usize) -> Self {
        Self { bytes, bit: 0, base }
    }
    fn offset(&self) -> u64 {
        u64::try_from(self.base.saturating_add(self.bit / 8)).unwrap_or(u64::MAX)
    }
    fn read(&mut self, count: u32) -> Result<u32, Malformed> {
        let end = self
            .bit
            .checked_add(
                usize::try_from(count).map_err(|_| Malformed::new(self.offset(), "MPEG-4 bit count overflow"))?,
            )
            .ok_or(Malformed::new(self.offset(), "MPEG-4 bit offset overflow"))?;
        let available = self
            .bytes
            .len()
            .checked_mul(8)
            .ok_or(Malformed::new(self.offset(), "MPEG-4 bit length overflow"))?;
        if count > 32 || end > available {
            return Err(Malformed::new(self.offset(), "truncated MPEG-4 VOL bitstream"));
        }
        let mut value = 0_u32;
        while self.bit < end {
            let byte_index = self.bit / 8;
            let bit_index = 7 - (self.bit % 8);
            let byte = *self
                .bytes
                .get(byte_index)
                .ok_or(Malformed::new(self.offset(), "truncated MPEG-4 VOL bitstream"))?;
            value = (value << 1) | u32::from((byte >> bit_index) & 1);
            self.bit += 1;
        }
        Ok(value)
    }
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_mul(8).saturating_sub(self.bit)
    }
    fn marker(&mut self) -> Result<(), Malformed> {
        if self.read(1)? == 1 {
            Ok(())
        } else {
            Err(Malformed::new(self.offset(), "invalid MPEG-4 VOL marker bit"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Ratio, parse};

    struct Writer {
        bits: Vec<bool>,
    }
    impl Writer {
        fn new() -> Self {
            Self { bits: Vec::new() }
        }
        fn put(&mut self, value: u32, count: u32) {
            for shift in (0..count).rev() {
                self.bits.push((value >> shift) & 1 != 0);
            }
        }
        fn bytes(self) -> Vec<u8> {
            let mut out = vec![0_u8; self.bits.len().div_ceil(8)];
            for (index, bit) in self.bits.into_iter().enumerate() {
                if bit {
                    if let Some(byte) = out.get_mut(index / 8) {
                        *byte |= 1 << (7 - (index % 8));
                    }
                }
            }
            out
        }
    }
    fn fixture_with_resolution(resolution: u32) -> Vec<u8> {
        let mut data = vec![0, 0, 1, 0xb0, 0x08, 0, 0, 1, 0x20];
        let mut bits = Writer::new();
        bits.put(0, 1);
        bits.put(1, 8);
        bits.put(0, 1);
        bits.put(1, 4); // base-layer id, square PAR
        bits.put(1, 1);
        bits.put(1, 2);
        bits.put(1, 1);
        bits.put(0, 1); // control, 4:2:0, low delay, no VBV
        bits.put(0, 2);
        bits.put(1, 1);
        bits.put(resolution, 16);
        bits.put(1, 1);
        bits.put(0, 1);
        bits.put(1, 1);
        bits.put(640, 13);
        bits.put(1, 1);
        bits.put(360, 13);
        bits.put(1, 1);
        bits.put(0, 1); // interlaced
        bits.put(1, 1); // OBMC disable
        bits.put(0, 1); // sprite usage (version 1: one bit)
        bits.put(0, 1); // not 8 bit
        bits.put(0, 1); // quantisation type
        bits.put(0xf, 4);
        data.extend(bits.bytes());
        data
    }
    fn fixture() -> Vec<u8> {
        fixture_with_resolution(25)
    }
    const REFERENCE_MP4_EXTRADATA: &[u8] = &[
        0, 0, 1, 0xb0, 0xf1, 0, 0, 1, 0xb5, 0xa9, 0x13, 0, 0, 1, 0, 0, 0, 1, 0x20, 0x08, 0xd4, 0xf8, 0x20, 0x1d, 0x08,
        0, 0xcd, 2, 4, 6, 0x14, 0x10, 0x3f, 0, 0, 1, 0xb2,
    ];
    const REFERENCE_SIMPLE_EXTRADATA: &[u8] = &[
        0, 0, 1, 0xb0, 1, 0, 0, 1, 0xb5, 0x89, 0x13, 0, 0, 1, 0, 0, 0, 1, 0x20, 0, 0xc4, 0xf8, 0x20, 0x1d, 0x88, 0,
        0xcd, 2, 4, 6, 0x14, 0x43, 0, 0, 1, 0xb2,
    ];
    /// `ffmpeg -c:v mpeg4 -flags +qpel` (Advanced Simple, version 5) and `-bf 2` in MP4, extradata up to the first picture
    ///; ffprobe prints `quarter_sample` true and false, `has_b_frames` 0 and 1.
    const QPEL_EXTRADATA: &[u8] = &[
        0x00, 0x00, 0x01, 0xb0, 0xf1, 0x00, 0x00, 0x01, 0xb5, 0xa9, 0x13, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
        0x20, 0x08, 0xd4, 0x8d, 0x88, 0x00, 0x55, 0x02, 0x04, 0x04, 0x94, 0x30, 0x3f, 0x00, 0x00, 0x01, 0xb2,
    ];
    const BFRAMES_EXTRADATA: &[u8] = &[
        0x00, 0x00, 0x01, 0xb0, 0xf1, 0x00, 0x00, 0x01, 0xb5, 0xa9, 0x13, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
        0x20, 0x08, 0xd4, 0x8d, 0x08, 0x00, 0x55, 0x02, 0x04, 0x04, 0x94, 0x10, 0x3f, 0x00, 0x00, 0x01, 0xb2,
    ];

    #[test]
    fn quarter_sample_and_low_delay_follow_the_vol_bits() {
        let qpel = parse(QPEL_EXTRADATA).expect("qpel extradata");
        assert!(qpel.quarter_sample);
        assert_eq!(qpel.low_delay, Some(true));
        let bframes = parse(BFRAMES_EXTRADATA).expect("B-frame extradata");
        assert!(!bframes.quarter_sample);
        assert_eq!(bframes.low_delay, Some(false));
        assert_eq!((bframes.vo_type, bframes.vol_control_parameters), (17, true));
    }

    #[test]
    fn vol_cut_short_before_quarter_sample_is_refused() {
        // The header up to the sprite bits only: the real reader needs the rest and a few bits more.
        assert!(parse(&QPEL_EXTRADATA[..27]).is_err());
    }

    #[test]
    fn profile_names_are_ffmpegs_including_its_spelling() {
        assert_eq!(super::profile_name(0), Some("Simple Profile"));
        assert_eq!(super::profile_name(10), Some("Code Scalable Profile"));
        assert_eq!(super::profile_name(15), Some("Advanced Simple Profile"));
        assert_eq!(super::profile_name(16), None);
    }

    #[test]
    fn studio_profile_vol_is_refused() {
        // VOL start code, random_access 0, vo_type 14 (studio).
        let data = [0, 0, 1, 0x20, 0b0000_0111, 0b0000_0000, 0, 0];
        assert!(super::parse(&data).is_err());
    }

    #[test]
    fn parses_profile_timing_size_aspect_and_interlace() {
        let parsed = parse(&fixture()).expect("valid MPEG-4 VOL");
        assert_eq!(parsed.profile, Some(0));
        assert_eq!(parsed.level, Some(0));
        assert_eq!(
            parsed.pixel_aspect_ratio,
            Some(Ratio {
                numerator: 1,
                denominator: 1
            })
        );
        assert_eq!(parsed.low_delay, Some(true));
        assert_eq!((parsed.width, parsed.height), (Some(640), Some(360)));
        assert_eq!(parsed.time_increment_resolution, 25);
        assert_eq!(parsed.interlaced, Some(false));
    }
    #[test]
    fn reference_mpeg4_extradata_matches_ffprobe_fields() {
        let parsed = parse(REFERENCE_MP4_EXTRADATA).expect("reference MPEG-4 extradata");
        assert_eq!(parsed.profile, Some(15));
        assert_eq!(parsed.level, Some(1));
        assert_eq!(parsed.width, Some(64));
        assert_eq!(parsed.height, Some(48));
        assert_eq!(
            parsed.pixel_aspect_ratio,
            Some(Ratio {
                numerator: 4,
                denominator: 3
            })
        );
    }
    #[test]
    fn reference_simple_profile_extradata_matches_ffprobe_fields() {
        let parsed = parse(REFERENCE_SIMPLE_EXTRADATA).expect("reference simple-profile extradata");
        assert_eq!(parsed.profile, Some(0));
        assert_eq!(parsed.level, Some(1));
        assert_eq!(parsed.width, Some(64));
        assert_eq!(parsed.height, Some(48));
        assert_eq!(
            parsed.pixel_aspect_ratio,
            Some(Ratio {
                numerator: 4,
                denominator: 3
            })
        );
    }
    #[test]
    fn truncated_and_mutated_headers_are_rejected() {
        let bytes = fixture();
        for end in 0..bytes.len() {
            assert!(parse(bytes.get(..end).unwrap_or_default()).is_err());
        }
        assert!(parse(&fixture_with_resolution(0)).is_err());
    }
    proptest::proptest! {
        #[test]
        fn arbitrary_vol_data_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
