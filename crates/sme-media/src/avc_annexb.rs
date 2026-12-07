// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
// Copyright (c) 2006 Baptiste Coudurier <baptiste.coudurier@smartjog.com>
// Derived from: ffmpeg/libavformat/avc.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/nal.c @ 1041abdc962f
// Modified: ported Annex B NAL conversion and AVCDecoderConfigurationRecord writing.

//! Converts H.264 Annex B NAL units to length-prefixed samples and builds an `avcC` record.

use crate::malformed::{Error, Malformed, Result};

/// Maximum number of bytes accepted for a single Annex B access unit.
/// The caller supplies a video packet; this cap bounds output allocation and scanning.
pub const MAX_ANNEX_B_BYTES: usize = 16 * 1024 * 1024;
/// Maximum SPS count represented by the five-bit `avcC` field.
pub const MAX_SPS_COUNT: usize = 31;
/// Maximum PPS count represented by the `avcC` count byte.
pub const MAX_PPS_COUNT: usize = u8::MAX as usize;

/// Parses Annex B start codes in source order and returns a four-byte-length-prefixed sample.
pub fn to_length_prefixed(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() > MAX_ANNEX_B_BYTES {
        return Err(Malformed::new(0, "AVC access unit exceeds limit").into());
    }
    let starts = start_codes(data);
    if starts.is_empty() {
        return Err(Malformed::new(0, "AVC start code not found").into());
    }
    let mut output = Vec::with_capacity(data.len());
    for (index, &(start, prefix)) in starts.iter().enumerate() {
        let nal_start = start
            .checked_add(prefix)
            .ok_or_else(|| Error::Malformed(Malformed::new(start as u64, "AVC start code overflow")))?;
        let mut nal_end = starts.get(index + 1).map_or(data.len(), |next| next.0);
        while nal_end > nal_start && data.get(nal_end - 1) == Some(&0) {
            nal_end -= 1;
        }
        let nal = data
            .get(nal_start..nal_end)
            .ok_or_else(|| Error::Malformed(Malformed::new(start as u64, "invalid AVC NAL bounds")))?;
        if nal.is_empty() {
            continue;
        }
        let size = u32::try_from(nal.len())
            .map_err(|_| Error::Malformed(Malformed::new(nal_start as u64, "AVC NAL exceeds length field")))?;
        output.extend_from_slice(&size.to_be_bytes());
        output.extend_from_slice(nal);
    }
    if output.is_empty() {
        return Err(Malformed::new(0, "AVC access unit has no NAL units").into());
    }
    Ok(output)
}

/// Builds the base AVCDecoderConfigurationRecord from Annex B SPS and PPS NAL units.
pub fn avcc_from_annexb(data: &[u8]) -> Result<Vec<u8>> {
    let sample = to_length_prefixed(data)?;
    let mut sps = Vec::new();
    let mut pps = Vec::new();
    let mut offset = 0usize;
    while offset < sample.len() {
        let length_end = offset
            .checked_add(4)
            .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "AVC length overflow")))?;
        let length_bytes = sample
            .get(offset..length_end)
            .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "truncated AVC NAL length")))?;
        let length_array: [u8; 4] = length_bytes
            .try_into()
            .map_err(|_| Error::Malformed(Malformed::new(offset as u64, "invalid AVC NAL length")))?;
        let length = usize::try_from(u32::from_be_bytes(length_array))
            .map_err(|_| Error::Malformed(Malformed::new(offset as u64, "AVC NAL length out of range")))?;
        let nal_start = length_end;
        let nal_end = nal_start
            .checked_add(length)
            .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "AVC NAL bounds overflow")))?;
        let nal = sample
            .get(nal_start..nal_end)
            .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "truncated AVC NAL")))?;
        let header = nal
            .first()
            .copied()
            .ok_or_else(|| Error::Malformed(Malformed::new(nal_start as u64, "empty AVC NAL")))?;
        match header & 0x1f {
            7 => sps.push(nal),
            8 => pps.push(nal),
            _ => {}
        }
        offset = nal_end;
    }
    if sps.is_empty() || pps.is_empty() {
        return Err(Malformed::new(data.len() as u64, "AVC SPS or PPS missing").into());
    }
    if sps.len() > MAX_SPS_COUNT || pps.len() > MAX_PPS_COUNT {
        return Err(Malformed::new(0, "AVC parameter set count exceeds avcC limit").into());
    }
    let first_sps = sps
        .first()
        .copied()
        .ok_or_else(|| Error::Malformed(Malformed::new(0, "AVC SPS missing")))?;
    if first_sps.len() < 4 {
        return Err(Malformed::new(0, "AVC SPS too short for avcC header").into());
    }
    let mut output = Vec::new();
    output.push(1);
    output.extend_from_slice(
        first_sps
            .get(1..4)
            .ok_or_else(|| Error::Malformed(Malformed::new(0, "AVC SPS too short for avcC header")))?,
    );
    output.push(0xff); // reserved bits and four-byte NAL length size
    output.push(
        0xe0 | u8::try_from(sps.len())
            .map_err(|_| Error::Malformed(Malformed::new(0, "AVC SPS count out of range")))?,
    );
    for nal in sps {
        append_parameter_set(&mut output, nal)?;
    }
    output
        .push(u8::try_from(pps.len()).map_err(|_| Error::Malformed(Malformed::new(0, "AVC PPS count out of range")))?);
    for nal in pps {
        append_parameter_set(&mut output, nal)?;
    }
    if !matches!(first_sps.get(1), Some(66 | 77 | 88)) {
        let (chroma, luma_depth, chroma_depth) = high_profile_fields(first_sps)?;
        output.push(0xfc | chroma);
        output.push(0xf8 | luma_depth);
        output.push(0xf8 | chroma_depth);
        output.push(0); // This port records SPS and PPS, not SPS_EXT NAL units.
    }
    Ok(output)
}

fn high_profile_fields(sps: &[u8]) -> Result<(u8, u8, u8)> {
    let payload = sps
        .get(4..)
        .ok_or_else(|| Error::Malformed(Malformed::new(0, "AVC high-profile SPS truncated")))?;
    let mut rbsp = Vec::with_capacity(payload.len());
    let mut zero_count = 0u8;
    for &byte in payload {
        if zero_count >= 2 && byte == 3 {
            zero_count = 0;
            continue;
        }
        rbsp.push(byte);
        zero_count = if byte == 0 { zero_count.saturating_add(1) } else { 0 };
    }
    let mut bits = BitReader { data: &rbsp, bit: 0 };
    let _seq_parameter_set_id = bits.ue()?;
    let chroma = bits.ue()?;
    if chroma > 3 {
        return Err(Malformed::new(0, "AVC chroma format out of range").into());
    }
    if chroma == 3 {
        let _separate_colour_plane_flag = bits.read(1)?;
    }
    let luma_depth = bits.ue()?;
    let chroma_depth = bits.ue()?;
    if luma_depth > 7 || chroma_depth > 7 {
        return Err(Malformed::new(0, "AVC bit depth out of range").into());
    }
    Ok((
        u8::try_from(chroma).map_err(|_| Error::Malformed(Malformed::new(0, "AVC chroma format out of range")))?,
        u8::try_from(luma_depth).map_err(|_| Error::Malformed(Malformed::new(0, "AVC bit depth out of range")))?,
        u8::try_from(chroma_depth).map_err(|_| Error::Malformed(Malformed::new(0, "AVC bit depth out of range")))?,
    ))
}

struct BitReader<'a> {
    data: &'a [u8],
    bit: usize,
}

impl BitReader<'_> {
    fn read(&mut self, count: usize) -> Result<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = self
                .data
                .get(self.bit / 8)
                .copied()
                .ok_or_else(|| Error::Malformed(Malformed::new(self.bit as u64 / 8, "truncated AVC SPS bits")))?;
            value = (value << 1) | u32::from((byte >> (7 - (self.bit % 8))) & 1);
            self.bit += 1;
        }
        Ok(value)
    }

    fn ue(&mut self) -> Result<u32> {
        let mut leading_zeroes = 0usize;
        while self.read(1)? == 0 {
            leading_zeroes += 1;
            if leading_zeroes > 31 {
                return Err(Malformed::new(self.bit as u64 / 8, "AVC SPS Exp-Golomb value too large").into());
            }
        }
        let suffix = self.read(leading_zeroes)?;
        Ok(((1u32 << leading_zeroes) - 1) + suffix)
    }
}

fn append_parameter_set(output: &mut Vec<u8>, nal: &[u8]) -> Result<()> {
    let length =
        u16::try_from(nal.len()).map_err(|_| Error::Malformed(Malformed::new(0, "AVC parameter set exceeds limit")))?;
    output.extend_from_slice(&length.to_be_bytes());
    output.extend_from_slice(nal);
    Ok(())
}

pub(crate) fn start_codes(data: &[u8]) -> Vec<(usize, usize)> {
    let mut starts = Vec::new();
    let mut index = 0usize;
    while index.checked_add(3).is_some_and(|end| end <= data.len()) {
        if data.get(index..index + 3) == Some(&[0, 0, 1]) {
            starts.push((index, 3));
            index += 3;
        } else if index.checked_add(4).is_some_and(|end| end <= data.len())
            && data.get(index..index + 4) == Some(&[0, 0, 0, 1])
        {
            starts.push((index, 4));
            index += 4;
        } else {
            index += 1;
        }
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn ts_first_keyframe_avcc_matches_ffmpeg_copy() {
        let bytes = include_bytes!("../tests/fixtures/avc_annexb_first_keyframe.h264");
        let expected = [
            0x01, 0x64, 0x00, 0x0a, 0xff, 0xe1, 0x00, 0x19, 0x67, 0x64, 0x00, 0x0a, 0xac, 0xd9, 0x44, 0x7f, 0x9f, 0x01,
            0x10, 0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x01, 0x40, 0xf1, 0x22, 0x59, 0x60, 0x01, 0x00, 0x04,
            0x68, 0xef, 0x8f, 0xcb, 0xfd, 0xf8, 0xf8, 0x00,
        ];
        assert_eq!(avcc_from_annexb(bytes).expect("fixture avcC"), expected);
    }

    #[test]
    fn converts_three_and_four_byte_start_codes() {
        let data = [0, 0, 0, 1, 0x67, 2, 0, 0, 1, 0x68, 3];
        assert_eq!(
            to_length_prefixed(&data).expect("converted"),
            [0, 0, 0, 2, 0x67, 2, 0, 0, 0, 2, 0x68, 3]
        );
    }

    #[test]
    fn truncated_and_mutated_annex_b_is_malformed() {
        for length in 0..9 {
            let data = [0, 0, 0, 1, 0x67, 1, 2, 3, 4];
            let _ = avcc_from_annexb(&data[..length]);
        }
        assert!(avcc_from_annexb(&[0, 0, 1, 0x67, 1]).is_err());
    }

    proptest! {
        #[test]
        fn random_annex_b_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let _ = avcc_from_annexb(&data);
        }
    }
}
