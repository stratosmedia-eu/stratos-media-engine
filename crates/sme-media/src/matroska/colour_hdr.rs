// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003-2008 The FFmpeg Project
// Copyright (c) 2003-2004 The FFmpeg project
// Copyright (c) 2003 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2016 Neil Birkbeck <neil.birkbeck@gmail.com>
// Copyright (c) Stratos Contributors. Modified: safe HDR metadata parser, 2026-10-26.
// Derived from: ffmpeg/libavformat/matroskadec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/matroska.h @ 1041abdc962f
// Derived from: ffmpeg/libavutil/rational.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/rational.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/mastering_display_metadata.h @ 1041abdc962f

//! Matroska `Colour` mastering-display and content-light metadata.

use super::{ebml, elements::id};
use crate::frame_rate::reduce;
use crate::malformed::{Malformed, Result};
use crate::probe::Rational;
use crate::source::ByteSource;

const MAX_CLL: u32 = 0x55BC;
const MAX_FALL: u32 = 0x55BD;
const MASTERING_META: u32 = 0x55D0;
const RED_X: u32 = 0x55D1;
const RED_Y: u32 = 0x55D2;
const GREEN_X: u32 = 0x55D3;
const GREEN_Y: u32 = 0x55D4;
const BLUE_X: u32 = 0x55D5;
const BLUE_Y: u32 = 0x55D6;
const WHITE_X: u32 = 0x55D7;
const WHITE_Y: u32 = 0x55D8;
const LUMINANCE_MAX: u32 = 0x55D9;
const LUMINANCE_MIN: u32 = 0x55DA;
const RATIONAL_MAX: u64 = i32::MAX as u64;

/// The `AVContentLightMetadata` values FFmpeg creates when both Matroska fields are non-zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentLightLevel {
    /// Maximum content light level; FFmpeg stores this as an unsigned 32-bit value.
    pub max_content: u32,
    /// Maximum frame-average light level; FFmpeg stores this as an unsigned 32-bit value.
    pub max_average: u32,
}

/// A mastering-display side-data payload, including FFmpeg's per-group presence flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MasteringDisplayMetadata {
    /// Red, green and blue CIE 1931 x/y coordinates, set only when all primaries and white point are positive.
    pub display_primaries: Option<[[Rational; 2]; 3]>,
    /// CIE 1931 white point, present with `display_primaries`.
    pub white_point: Option<[Rational; 2]>,
    /// Minimum and maximum luminance, present only when the source's min/max/count conditions hold.
    pub luminance: Option<[Rational; 2]>,
}

/// Side-data values derived from one Matroska `Colour` master element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ColourHdrMetadata {
    /// Content-light side data, emitted only when both `MaxCLL` and `MaxFALL` are non-zero.
    pub content_light_level: Option<ContentLightLevel>,
    /// Mastering-display side data, emitted when primaries or luminance are present.
    pub mastering_display: Option<MasteringDisplayMetadata>,
}

/// Reads a Matroska `Colour` element and derives FFmpeg's mastering-display and content-light side data.
pub fn parse(source: &mut dyn ByteSource, colour: &ebml::ElementHeader) -> Result<ColourHdrMetadata> {
    if colour.id != id::COLOUR {
        return Err(Malformed::new(colour.offset, "not a Matroska Colour element").into());
    }

    let mut raw = RawColour::default();
    for child in ebml::children(source, colour)? {
        match child.id {
            MAX_CLL => raw.max_cll = read_uint(source, &child)?,
            MAX_FALL => raw.max_fall = read_uint(source, &child)?,
            MASTERING_META => read_mastering(source, &child, &mut raw.mastering)?,
            _ => {}
        }
    }

    // `AVContentLightMetadata` holds `unsigned` fields: C keeps the low 32 bits of the 64-bit element value.
    let low32 = |value: u64| u32::try_from(value & u64::from(u32::MAX)).unwrap_or(u32::MAX);
    let content_light_level = (raw.max_cll != 0 && raw.max_fall != 0).then_some(ContentLightLevel {
        max_content: low32(raw.max_cll),
        max_average: low32(raw.max_fall),
    });

    let mastering = raw.mastering;
    let has_primaries = mastering.red_x > 0.0
        && mastering.red_y > 0.0
        && mastering.green_x > 0.0
        && mastering.green_y > 0.0
        && mastering.blue_x > 0.0
        && mastering.blue_y > 0.0
        && mastering.white_x > 0.0
        && mastering.white_y > 0.0;
    let has_luminance = mastering.max_luminance > mastering.min_luminance
        && mastering.min_luminance >= 0.0
        && mastering.min_luminance_present;
    let mastering_display = (has_primaries || has_luminance).then(|| MasteringDisplayMetadata {
        display_primaries: has_primaries.then(|| {
            [
                [to_av_rational(mastering.red_x), to_av_rational(mastering.red_y)],
                [to_av_rational(mastering.green_x), to_av_rational(mastering.green_y)],
                [to_av_rational(mastering.blue_x), to_av_rational(mastering.blue_y)],
            ]
        }),
        white_point: has_primaries.then(|| [to_av_rational(mastering.white_x), to_av_rational(mastering.white_y)]),
        luminance: has_luminance.then(|| {
            [
                to_av_rational(mastering.min_luminance),
                to_av_rational(mastering.max_luminance),
            ]
        }),
    });

    Ok(ColourHdrMetadata {
        content_light_level,
        mastering_display,
    })
}

fn read_uint(source: &mut dyn ByteSource, header: &ebml::ElementHeader) -> Result<u64> {
    let bytes = ebml::read_payload(source, header)?;
    ebml::parse_uint(&bytes, header.data_offset()).map_err(Into::into)
}

fn read_mastering(source: &mut dyn ByteSource, header: &ebml::ElementHeader, raw: &mut RawMastering) -> Result<()> {
    for child in ebml::children(source, header)? {
        let bytes = ebml::read_payload(source, &child)?;
        let value = ebml::parse_float(&bytes, child.data_offset())?;
        match child.id {
            RED_X => raw.red_x = value,
            RED_Y => raw.red_y = value,
            GREEN_X => raw.green_x = value,
            GREEN_Y => raw.green_y = value,
            BLUE_X => raw.blue_x = value,
            BLUE_Y => raw.blue_y = value,
            WHITE_X => raw.white_x = value,
            WHITE_Y => raw.white_y = value,
            LUMINANCE_MAX => raw.max_luminance = value,
            LUMINANCE_MIN => {
                raw.min_luminance = value;
                raw.min_luminance_present = true;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Mirrors `av_d2q(value, INT_MAX)` for the non-negative values admitted by the source's `has_*` checks.
fn to_av_rational(value: f64) -> Rational {
    if value.is_nan() {
        return Rational { num: 0, den: 0 };
    }
    if value < 0.0 {
        return Rational { num: 0, den: 0 };
    }
    if value > f64::from(i32::MAX) + 3.0 {
        return Rational { num: 1, den: 0 };
    }
    let exponent = if value == 0.0 {
        0
    } else {
        (((value.to_bits() >> 52) & 0x7ff) as i32 - 1023).max(0)
    };
    let denominator = 1_u64 << (62 - exponent as u32);
    let numerator = (value * denominator as f64 + 0.5).floor() as u64;
    reduce(numerator, denominator, RATIONAL_MAX)
}

#[derive(Debug, Clone, Copy, Default)]
struct RawColour {
    max_cll: u64,
    max_fall: u64,
    mastering: RawMastering,
}

#[derive(Debug, Clone, Copy, Default)]
struct RawMastering {
    red_x: f64,
    red_y: f64,
    green_x: f64,
    green_y: f64,
    blue_x: f64,
    blue_y: f64,
    white_x: f64,
    white_y: f64,
    max_luminance: f64,
    min_luminance: f64,
    min_luminance_present: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const HDR10_MKV: &[u8] = include_bytes!("../../tests/fixtures/hdr/hevc10_hdr10_mastering.mkv");

    #[test]
    fn generated_hdr10_mkv_matches_ffprobe_side_data() {
        let mut source = SliceSource::new(HDR10_MKV);
        let nodes = ebml::walk(&mut source).expect("valid fixture");
        let colour = nodes
            .iter()
            .find(|node| node.header.id == id::COLOUR)
            .expect("Colour element");
        let metadata = parse(&mut source, &colour.header).expect("HDR metadata");
        assert_eq!(
            metadata.content_light_level,
            Some(ContentLightLevel {
                max_content: 1000,
                max_average: 400,
            })
        );
        let mastering = metadata.mastering_display.expect("mastering display side data");
        assert_eq!(
            mastering.display_primaries,
            Some([[r(17, 25), r(8, 25)], [r(53, 200), r(69, 100)], [r(3, 20), r(3, 50)],])
        );
        assert_eq!(mastering.white_point, Some([r(3127, 10000), r(329, 1000)]));
        assert_eq!(mastering.luminance, Some([r(1, 200), r(1000, 1)]));
    }

    #[test]
    fn emits_each_side_data_group_only_under_ffmpeg_conditions() {
        let colour = element(
            0x55b0,
            &[
                element(MAX_CLL, &[0x03, 0xe8]),
                element(MAX_FALL, &[0]),
                element(MASTERING_META, &element(LUMINANCE_MIN, &float(0.005))),
            ]
            .concat(),
        );
        let parsed = parse_colour_payload(&colour).expect("valid Colour");
        assert_eq!(parsed.content_light_level, None);
        assert_eq!(parsed.mastering_display, None);

        let colour = element(
            0x55b0,
            &[
                element(MAX_CLL, &[0x03, 0xe8]),
                element(MAX_FALL, &[0x01, 0x90]),
                element(
                    MASTERING_META,
                    &[
                        element(RED_X, &float(0.68)),
                        element(RED_Y, &float(0.32)),
                        element(GREEN_X, &float(0.265)),
                        element(GREEN_Y, &float(0.69)),
                        element(BLUE_X, &float(0.15)),
                        element(BLUE_Y, &float(0.06)),
                        element(WHITE_X, &float(0.3127)),
                        element(WHITE_Y, &float(0.329)),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        );
        let parsed = parse_colour_payload(&colour).expect("valid Colour");
        assert!(parsed.content_light_level.is_some());
        let mastering = parsed.mastering_display.expect("complete primaries");
        assert!(mastering.display_primaries.is_some());
        assert!(mastering.luminance.is_none());
    }

    #[test]
    fn rejects_wrong_parent_and_malformed_floats() {
        let mut source = SliceSource::new(&[]);
        let wrong = header(0x55b1, 0, 0);
        assert!(parse(&mut source, &wrong).is_err());

        let colour = element(0x55b0, &element(MASTERING_META, &element(RED_X, &[1, 2, 3])));
        assert!(parse_colour_payload(&colour).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_colour_children_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..1024)) {
            let mut source = SliceSource::new(&data);
            let parent = header(id::COLOUR, 0, data.len() as u64);
            let _ = parse(&mut source, &parent);
        }
    }

    fn parse_colour_payload(data: &[u8]) -> Result<ColourHdrMetadata> {
        let mut source = SliceSource::new(data);
        let total = source.len();
        let parent = ebml::read_header(&mut source, 0, total)?;
        parse(&mut source, &parent)
    }

    fn header(id: u32, offset: u64, size: u64) -> ebml::ElementHeader {
        ebml::ElementHeader {
            offset,
            id,
            header_size: 0,
            data_size: size.min(crate::limits::MAX_METADATA_BOX_SIZE),
            unknown_size: false,
        }
    }

    fn r(num: u64, den: u64) -> Rational {
        Rational { num, den }
    }

    fn float(value: f64) -> Vec<u8> {
        value.to_be_bytes().to_vec()
    }

    fn element(id: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let id_bytes = id.to_be_bytes();
        let first = id_bytes.iter().position(|&byte| byte != 0).expect("nonzero EBML ID");
        out.extend_from_slice(&id_bytes[first..]);
        let size = payload.len() as u64;
        if size < 126 {
            out.push(size as u8 | 0x80);
        } else {
            out.extend_from_slice(&[0x40 | ((size >> 8) as u8), size as u8]);
        }
        out.extend_from_slice(payload);
        out
    }
}
