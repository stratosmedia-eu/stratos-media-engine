// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at free dot fr>
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: parse HDR box payloads, 2026-10-25.
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f

//! HDR mastering-display and content-light box payloads from ISO BMFF.

use crate::malformed::{Error, Malformed, Result};

/// Maximum payload accepted for an HDR metadata box (64 KiB).
const MAX_HDR_BOX_BYTES: usize = 65_536;

/// A mastering-display box's integer values and their source units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MasteringDisplay {
    /// Display primaries in red, green, blue order.
    pub primaries: [[u16; 2]; 3],
    /// White point coordinates.
    pub white_point: [u16; 2],
    /// Maximum display luminance.
    pub max_luminance: u32,
    /// Minimum display luminance.
    pub min_luminance: u32,
    /// Denominator for chromaticity coordinates.
    pub chroma_denominator: u32,
    /// Denominator for maximum luminance.
    pub max_luminance_denominator: u32,
    /// Denominator for minimum luminance.
    pub min_luminance_denominator: u32,
}

/// Content light level information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentLight {
    /// Maximum content light level, in cd/m².
    pub max_cll: u16,
    /// Maximum frame-average light level, in cd/m².
    pub max_fall: u16,
}

/// Parsed supported HDR metadata box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrBox {
    /// Mastering Display Color Volume (`mdcv`), coordinates ordered by RGB after parsing.
    Mdcv(MasteringDisplay),
    /// Apple's Mastering Display Metadata (`SmDm`), coordinates are in wire order.
    SmDm(MasteringDisplay),
    /// Content Light Level Info (`clli`).
    Clli(ContentLight),
    /// FullBox Content Light Level (`CoLL`).
    CoLl(ContentLight),
}

/// Parses one of the four supported HDR box payloads, excluding its MP4 box header.
pub fn parse_hdr_box(kind: [u8; 4], bytes: &[u8]) -> Result<HdrBox> {
    if bytes.len() > MAX_HDR_BOX_BYTES {
        return Err(malformed(MAX_HDR_BOX_BYTES, "HDR box exceeds limit"));
    }
    match &kind {
        b"mdcv" => parse_mastering(bytes, false).map(HdrBox::Mdcv),
        b"SmDm" => parse_mastering(bytes, true).map(HdrBox::SmDm),
        b"clli" => parse_light(bytes, false).map(HdrBox::Clli),
        b"CoLL" => parse_light(bytes, true).map(HdrBox::CoLl),
        _ => Err(malformed(0, "unsupported HDR box type")),
    }
}

fn parse_mastering(bytes: &[u8], full_box: bool) -> Result<MasteringDisplay> {
    let (base, chroma_denominator, max_denominator, min_denominator) = if full_box {
        require_size(bytes, 28)?;
        if read_u8(bytes, 0)? != 0 {
            return Err(Error::Unsupported("HDR mastering box version"));
        }
        (4, 1 << 16, 1 << 8, 1 << 14)
    } else {
        require_size(bytes, 24)?;
        (0, 50_000, 10_000, 10_000)
    };
    let raw = [
        read_pair(bytes, base)?,
        read_pair(bytes, base + 4)?,
        read_pair(bytes, base + 8)?,
    ];
    let [first, second, third] = raw;
    let primaries = if full_box {
        [first, second, third]
    } else {
        [third, first, second]
    };
    let white_point = read_pair(bytes, base + 12)?;
    Ok(MasteringDisplay {
        primaries,
        white_point,
        max_luminance: read_u32(bytes, base + 16)?,
        min_luminance: read_u32(bytes, base + 20)?,
        chroma_denominator,
        max_luminance_denominator: max_denominator,
        min_luminance_denominator: min_denominator,
    })
}

fn parse_light(bytes: &[u8], full_box: bool) -> Result<ContentLight> {
    let offset = if full_box {
        require_size(bytes, 8)?;
        if read_u8(bytes, 0)? != 0 {
            return Err(Error::Unsupported("HDR content-light box version"));
        }
        4
    } else {
        require_size(bytes, 4)?;
        0
    };
    Ok(ContentLight {
        max_cll: read_u16(bytes, offset)?,
        max_fall: read_u16(bytes, offset + 2)?,
    })
}

fn read_pair(bytes: &[u8], offset: usize) -> Result<[u16; 2]> {
    Ok([read_u16(bytes, offset)?, read_u16(bytes, offset + 2)?])
}

fn read_u8(bytes: &[u8], offset: usize) -> Result<u8> {
    bytes
        .get(offset)
        .copied()
        .ok_or_else(|| malformed(offset, "truncated HDR box"))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    bytes
        .get(offset..offset.saturating_add(2))
        .and_then(|part| <[u8; 2]>::try_from(part).ok())
        .map(u16::from_be_bytes)
        .ok_or_else(|| malformed(offset, "truncated HDR box"))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    bytes
        .get(offset..offset.saturating_add(4))
        .and_then(|part| <[u8; 4]>::try_from(part).ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| malformed(offset, "truncated HDR box"))
}

fn require_size(bytes: &[u8], size: usize) -> Result<()> {
    if bytes.len() < size {
        Err(malformed(bytes.len(), "truncated HDR box"))
    } else {
        Ok(())
    }
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append_u16(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_be_bytes());
    }

    fn append_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_be_bytes());
    }

    #[test]
    fn mdcv_and_clli_values_match_generated_x265_metadata() {
        // Reference FFmpeg 8.1.3 + libx265 x265-params master-display=...:max-cll=1000,400.
        let mut mdcv = Vec::new();
        for value in [13250, 34500, 7500, 3000, 34000, 16000, 15635, 16450] {
            append_u16(&mut mdcv, value);
        }
        append_u32(&mut mdcv, 10_000_000);
        append_u32(&mut mdcv, 50);
        let parsed = parse_hdr_box(*b"mdcv", &mdcv);
        assert!(matches!(parsed, Ok(HdrBox::Mdcv(_))));
        let Ok(HdrBox::Mdcv(mastering)) = parsed else { return };
        assert_eq!(
            mastering.primaries,
            [[34_000, 16_000], [13_250, 34_500], [7_500, 3_000]]
        );
        assert_eq!(mastering.white_point, [15_635, 16_450]);
        assert_eq!((mastering.max_luminance, mastering.min_luminance), (10_000_000, 50));
        assert_eq!(mastering.chroma_denominator, 50_000);
        assert_eq!(mastering.max_luminance_denominator, 10_000);

        let light = [3, 232, 1, 144];
        assert!(matches!(
            parse_hdr_box(*b"clli", &light),
            Ok(HdrBox::Clli(ContentLight {
                max_cll: 1000,
                max_fall: 400
            }))
        ));
    }

    #[test]
    fn smdm_and_coll_versions_and_truncation_are_checked() {
        let mut smdm = vec![0, 0, 0, 0];
        for value in [34_000, 16_000, 13_250, 34_500, 7_500, 3_000, 15_635, 16_450] {
            append_u16(&mut smdm, value);
        }
        append_u32(&mut smdm, 10_000_000);
        append_u32(&mut smdm, 50);
        assert!(matches!(parse_hdr_box(*b"SmDm", &smdm), Ok(HdrBox::SmDm(_))));
        assert!(matches!(
            parse_hdr_box(*b"CoLL", &[0, 0, 0, 0, 3, 232, 1, 144]),
            Ok(HdrBox::CoLl(ContentLight {
                max_cll: 1000,
                max_fall: 400
            }))
        ));
        assert!(parse_hdr_box(*b"SmDm", &[1, 0, 0, 0, 0]).is_err());
        assert!(parse_hdr_box(*b"CoLL", &[0, 0, 0, 0]).is_err());
        assert!(parse_hdr_box(*b"mdcv", &[0; 23]).is_err());
        assert!(parse_hdr_box(*b"clli", &[0; 3]).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_hdr_payloads_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            for kind in [*b"mdcv", *b"SmDm", *b"clli", *b"CoLL"] {
                let _ = parse_hdr_box(kind, &bytes);
            }
        }
    }
}
