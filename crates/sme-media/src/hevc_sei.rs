// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
// Copyright (c) 2003 Michael Niedermayer <michaelni@gmx.at>
// Copyright (C) 2012 - 2013 Guillaume Martres
// Copyright (C) 2012 - 2013 Gildas Cocherel
// Copyright (C) 2013 Vittorio Giovara
// Derived from: ffmpeg/libavcodec/h2645_sei.c @ 1041abdc962f
// Modified: ported HEVC/H.264 mastering-display and content-light SEI payload reads.

//! Reads the fixed mastering-display and content-light SEI payloads used by HEVC.

use crate::malformed::{Error, Malformed, Result};

/// Mastering display metadata carried by an SEI payload of type 137.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MasteringDisplay {
    /// Red, green and blue chromaticity coordinates in bitstream order.
    pub display_primaries: [[u16; 2]; 3],
    /// White point chromaticity coordinates.
    pub white_point: [u16; 2],
    /// Maximum mastering luminance in units of 1/10000 cd/m².
    pub max_luminance: u32,
    /// Minimum mastering luminance in units of 1/10000 cd/m².
    pub min_luminance: u32,
}

/// Content light metadata carried by an SEI payload of type 144.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentLight {
    /// Maximum content light level in cd/m².
    pub max_content_light_level: u16,
    /// Maximum picture-average light level in cd/m².
    pub max_pic_average_light_level: u16,
}

/// Decodes the fixed 24-byte mastering-display SEI payload.
pub fn decode_mastering_display_info(data: &[u8]) -> Result<MasteringDisplay> {
    if data.len() < 24 {
        return Err(Malformed::new(data.len() as u64, "truncated mastering-display SEI").into());
    }
    let mut display_primaries = [[0u16; 2]; 3];
    for (index, primary) in display_primaries.iter_mut().enumerate() {
        let offset = index
            .checked_mul(4)
            .ok_or_else(|| Error::Malformed(Malformed::new(0, "mastering-display SEI offset overflow")))?;
        *primary = [read_u16(data, offset)?, read_u16(data, offset + 2)?];
    }
    let white_point = [read_u16(data, 12)?, read_u16(data, 14)?];
    Ok(MasteringDisplay {
        display_primaries,
        white_point,
        max_luminance: read_u32(data, 16)?,
        min_luminance: read_u32(data, 20)?,
    })
}

/// Decodes the fixed 4-byte content-light SEI payload.
pub fn decode_content_light_info(data: &[u8]) -> Result<ContentLight> {
    if data.len() < 4 {
        return Err(Malformed::new(data.len() as u64, "truncated content-light SEI").into());
    }
    Ok(ContentLight {
        max_content_light_level: read_u16(data, 0)?,
        max_pic_average_light_level: read_u16(data, 2)?,
    })
}

fn read_u16(data: &[u8], offset: usize) -> Result<u16> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "SEI bounds overflow")))?;
    let bytes = data
        .get(offset..end)
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "truncated SEI value")))?;
    let pair: [u8; 2] = bytes
        .try_into()
        .map_err(|_| Error::Malformed(Malformed::new(offset as u64, "invalid SEI 16-bit value")))?;
    Ok(u16::from_be_bytes(pair))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "SEI bounds overflow")))?;
    let bytes = data
        .get(offset..end)
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "truncated SEI value")))?;
    let quad: [u8; 4] = bytes
        .try_into()
        .map_err(|_| Error::Malformed(Malformed::new(offset as u64, "invalid SEI 32-bit value")))?;
    Ok(u32::from_be_bytes(quad))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn mastering_display_matches_job18_boxes() {
        let mut payload = Vec::new();
        for value in [13_250u16, 34_500, 7_500, 3_000, 34_000, 16_000, 15_635, 16_450] {
            payload.extend_from_slice(&value.to_be_bytes());
        }
        payload.extend_from_slice(&10_000_000u32.to_be_bytes());
        payload.extend_from_slice(&50u32.to_be_bytes());
        assert_eq!(
            decode_mastering_display_info(&payload).expect("mdcv payload"),
            MasteringDisplay {
                display_primaries: [[13_250, 34_500], [7_500, 3_000], [34_000, 16_000]],
                white_point: [15_635, 16_450],
                max_luminance: 10_000_000,
                min_luminance: 50,
            }
        );
    }

    #[test]
    fn content_light_matches_job18_boxes_and_truncation_is_malformed() {
        let payload = [0x03, 0xe8, 0x01, 0x90];
        assert_eq!(
            decode_content_light_info(&payload).expect("clli payload"),
            ContentLight {
                max_content_light_level: 1000,
                max_pic_average_light_level: 400,
            }
        );
        assert!(decode_content_light_info(&payload[..3]).is_err());
        assert!(decode_mastering_display_info(&payload).is_err());
    }

    proptest! {
        #[test]
        fn random_sei_payloads_never_panic(data in proptest::collection::vec(any::<u8>(), 0..64)) {
            let _ = decode_mastering_display_info(&data);
            let _ = decode_content_light_info(&data);
        }
    }
}
