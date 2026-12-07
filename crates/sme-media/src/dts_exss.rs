// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2016 foo86
// This file is part of FFmpeg.
// Copyright (c) Stratos Contributors. Modified: safe Rust EXSS header port, 2026-10-26.
// Derived from: ffmpeg/libavcodec/dca_exss.c @ 1041abdc962f

//! DTS extension substream headers, asset descriptors, and component offsets.

use crate::malformed::{Malformed, Result};

/// FFmpeg's EXSS parser takes one audio presentation (`ff_dca_exss_parse` asks for a sample above it, PATCHWELCOME);
/// the syntax allows eight.
const MAX_PRESENTATIONS: usize = 1;
/// FFmpeg's EXSS parser takes one audio asset (PATCHWELCOME above it); the syntax allows eight.
const MAX_ASSETS: usize = 1;

/// The size and location of an encoded asset in an EXSS packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetSize {
    /// Byte offset of the encoded asset from the start of the EXSS packet.
    pub offset: usize,
    /// Encoded asset size in bytes.
    pub size: usize,
    /// Parsed coding component mask.
    pub extension_mask: u16,
    /// Component byte ranges in FFmpeg's core, XBR, XXCH, X96, LBR, XLL order.
    pub components: Vec<ComponentRange>,
}

/// Byte range of one encoded component inside an asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComponentRange {
    /// EXSS component mask bit.
    pub mask: u16,
    /// Byte offset from the beginning of the packet.
    pub offset: usize,
    /// Component size in bytes.
    pub size: usize,
}

/// Header fields and encoded asset sizes from a DTS extension substream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExssHeader {
    /// Extension substream index.
    pub index: u8,
    /// Header size in bytes, including the sync word.
    pub header_size: usize,
    /// Complete EXSS packet size in bytes.
    pub frame_size: usize,
    /// Active extension substream masks, one per presentation.
    pub active_exss_masks: Vec<u8>,
    /// Encoded asset byte ranges.
    pub assets: Vec<AssetSize>,
}

/// Parses the EXSS header, asset descriptors, extension masks, and component offsets.
pub fn parse(data: &[u8]) -> Result<ExssHeader> {
    let mut bits = BitReader::new(data);
    if bits.read(32)? != 0x6458_2025 {
        return Err(Malformed::new(0, "invalid EXSS sync word").into());
    }
    let _user_defined = bits.read(8)?;
    let index = u8::try_from(bits.read(2)?).map_err(|_| Malformed::new(4, "invalid EXSS index"))?;
    let wide_header = bits.read(1)? != 0;
    let header_size = usize::try_from(bits.read(if wide_header { 12 } else { 8 })? + 1)
        .map_err(|_| Malformed::new(5, "invalid EXSS header size"))?;
    let size_bits = if wide_header { 20 } else { 16 };
    let frame_size =
        usize::try_from(bits.read(size_bits)? + 1).map_err(|_| Malformed::new(7, "invalid EXSS frame size"))?;
    if frame_size > data.len() {
        return Err(Malformed::new(7, "EXSS frame exceeds input").into());
    }
    if header_size > frame_size || header_size > data.len() {
        return Err(Malformed::new(5, "EXSS header exceeds frame").into());
    }

    let static_fields = bits.read(1)? != 0;
    let (npresents, nassets, active_exss_masks, mix_metadata_enabled, mix_output_channels) = if static_fields {
        bits.skip(2 + 3)?;
        if bits.read(1)? != 0 {
            bits.skip(36)?;
        }
        let npresents =
            usize::try_from(bits.read(3)? + 1).map_err(|_| Malformed::new(0, "invalid EXSS presentation count"))?;
        let nassets = usize::try_from(bits.read(3)? + 1).map_err(|_| Malformed::new(0, "invalid EXSS asset count"))?;
        if npresents > MAX_PRESENTATIONS || nassets > MAX_ASSETS {
            return Err(Malformed::new(0, "EXSS count exceeds limit").into());
        }
        let mut masks = Vec::with_capacity(npresents);
        for _ in 0..npresents {
            masks.push(
                u8::try_from(bits.read(usize::from(index) + 1)?)
                    .map_err(|_| Malformed::new(0, "invalid EXSS presentation mask"))?,
            );
        }
        for mask in &masks {
            let active_assets = usize::try_from(mask.count_ones()).unwrap_or(0);
            bits.skip(
                active_assets
                    .checked_mul(8)
                    .ok_or(Malformed::new(bits.byte_offset(), "EXSS mask size overflow"))?,
            )?;
        }
        let mix_metadata_enabled = bits.read(1)? != 0;
        let mut mix_output_channels = Vec::new();
        if mix_metadata_enabled {
            bits.skip(2)?;
            let speaker_mask_bits = usize::try_from(bits.read(2)? + 1).unwrap_or(1) * 4;
            let configs = usize::try_from(bits.read(2)? + 1).unwrap_or(1);
            for _ in 0..configs {
                mix_output_channels.push(count_speakers(bits.read(speaker_mask_bits)?));
            }
        }
        (npresents, nassets, masks, mix_metadata_enabled, mix_output_channels)
    } else {
        (1, 1, Vec::new(), false, Vec::new())
    };
    if npresents > MAX_PRESENTATIONS || nassets > MAX_ASSETS {
        return Err(Malformed::new(0, "EXSS count exceeds limit").into());
    }

    let mut offset = header_size;
    let mut assets = Vec::with_capacity(nassets);
    for _ in 0..nassets {
        let size = usize::try_from(bits.read(size_bits)? + 1)
            .map_err(|_| Malformed::new(bits.byte_offset(), "invalid EXSS asset size"))?;
        let offset_u64 = u64::try_from(offset).unwrap_or(u64::MAX);
        let end = offset
            .checked_add(size)
            .ok_or(Malformed::new(offset_u64, "EXSS asset size overflow"))?;
        if end > frame_size {
            return Err(Malformed::new(offset_u64, "EXSS asset exceeds frame").into());
        }
        assets.push(AssetSize {
            offset,
            size,
            extension_mask: 0,
            components: Vec::new(),
        });
        offset = end;
    }

    for asset in &mut assets {
        let descriptor_start = bits.position;
        let descriptor_size = usize::try_from(bits.read(9)? + 1)
            .map_err(|_| Malformed::new(bits.byte_offset(), "invalid EXSS descriptor size"))?;
        let descriptor_end = descriptor_start
            .checked_add(
                descriptor_size
                    .checked_mul(8)
                    .ok_or(Malformed::new(bits.byte_offset(), "EXSS descriptor size overflow"))?,
            )
            .ok_or(Malformed::new(bits.byte_offset(), "EXSS descriptor size overflow"))?;
        bits.skip(3)?; // asset index
        let mut embedded_stereo = false;
        let mut embedded_6ch = false;
        let mut total_channels = 1_usize;
        if static_fields {
            skip_static_descriptor(&mut bits, &mut total_channels, &mut embedded_stereo, &mut embedded_6ch)?;
        }
        let drc_present = bits.read(1)? != 0;
        if drc_present {
            bits.skip(8)?;
        }
        if bits.read(1)? != 0 {
            bits.skip(5)?;
        }
        if drc_present && embedded_stereo {
            bits.skip(8)?;
        }
        if mix_metadata_enabled && bits.read(1)? != 0 {
            skip_mix_descriptor(
                &mut bits,
                total_channels,
                embedded_stereo,
                embedded_6ch,
                &mix_output_channels,
            )?;
        }
        let coding_mode = bits.read(2)?;
        let mut sizes = Vec::new();
        match coding_mode {
            0 => {
                asset.extension_mask = u16::try_from(bits.read(12)?)
                    .map_err(|_| Malformed::new(bits.byte_offset(), "invalid EXSS extension mask"))?;
                if asset.extension_mask & 0x010 != 0 {
                    sizes.push((0x010, usize::try_from(bits.read(14)? + 1).unwrap_or(1)));
                    if bits.read(1)? != 0 {
                        bits.skip(2)?;
                    }
                }
                if asset.extension_mask & 0x020 != 0 {
                    sizes.push((0x020, usize::try_from(bits.read(14)? + 1).unwrap_or(1)));
                }
                if asset.extension_mask & 0x040 != 0 {
                    sizes.push((0x040, usize::try_from(bits.read(14)? + 1).unwrap_or(1)));
                }
                if asset.extension_mask & 0x080 != 0 {
                    sizes.push((0x080, usize::try_from(bits.read(12)? + 1).unwrap_or(1)));
                }
                if asset.extension_mask & 0x100 != 0 {
                    sizes.push((0x100, usize::try_from(bits.read(14)? + 1).unwrap_or(1)));
                    if bits.read(1)? != 0 {
                        bits.skip(2)?;
                    }
                }
                if asset.extension_mask & 0x200 != 0 {
                    sizes.push((0x200, parse_xll_size(&mut bits, size_bits)?));
                }
                if asset.extension_mask & 0x400 != 0 {
                    bits.skip(16)?;
                }
                if asset.extension_mask & 0x800 != 0 {
                    bits.skip(16)?;
                }
            }
            1 => {
                asset.extension_mask = 0x200;
                sizes.push((0x200, parse_xll_size(&mut bits, size_bits)?));
            }
            2 => {
                asset.extension_mask = 0x100;
                sizes.push((0x100, usize::try_from(bits.read(14)? + 1).unwrap_or(1)));
                if bits.read(1)? != 0 {
                    bits.skip(2)?;
                }
            }
            3 => {
                bits.skip(14 + 8)?;
                if bits.read(1)? != 0 {
                    bits.skip(3)?;
                }
            }
            _ => return Err(Malformed::new(bits.byte_offset(), "invalid EXSS coding mode").into()),
        }
        if asset.extension_mask & 0x200 != 0 {
            bits.skip(3)?;
        }
        if bits.position > descriptor_end || descriptor_end > header_size.saturating_mul(8) {
            return Err(Malformed::new(bits.byte_offset(), "EXSS descriptor exceeds header").into());
        }
        bits.seek(descriptor_end)?;
        let mut component_offset = asset.offset;
        for (mask, size) in sizes {
            let end = component_offset
                .checked_add(size)
                .ok_or(Malformed::new(bits.byte_offset(), "EXSS component size overflow"))?;
            if end > asset.offset.saturating_add(asset.size) {
                return Err(Malformed::new(bits.byte_offset(), "EXSS component exceeds asset").into());
            }
            asset.components.push(ComponentRange {
                mask,
                offset: component_offset,
                size,
            });
            component_offset = end;
        }
    }
    Ok(ExssHeader {
        index,
        header_size,
        frame_size,
        active_exss_masks,
        assets,
    })
}

fn count_speakers(mask: u32) -> usize {
    usize::try_from(((mask & 0xffff) | ((mask & 0xae66) << 16)).count_ones()).unwrap_or(0)
}

fn parse_xll_size(bits: &mut BitReader<'_>, size_bits: usize) -> Result<usize> {
    let size = usize::try_from(bits.read(size_bits)? + 1).unwrap_or(1);
    let one_to_one_map = bits.read(1)? != 0;
    if one_to_one_map {
        bits.skip(4)?;
        let delay_width = usize::try_from(bits.read(5)? + 1).unwrap_or(1);
        bits.skip(delay_width + size_bits)?;
    }
    Ok(size)
}

fn skip_static_descriptor(
    bits: &mut BitReader<'_>,
    total: &mut usize,
    stereo: &mut bool,
    six_channel: &mut bool,
) -> Result<()> {
    if bits.read(1)? != 0 {
        bits.skip(4)?;
    }
    if bits.read(1)? != 0 {
        bits.skip(24)?;
    }
    if bits.read(1)? != 0 {
        let text_size = usize::try_from(bits.read(10)? + 1).unwrap_or(1);
        bits.skip(
            text_size
                .checked_mul(8)
                .ok_or(Malformed::new(bits.byte_offset(), "EXSS text size overflow"))?,
        )?;
    }
    bits.skip(5 + 4)?;
    *total = usize::try_from(bits.read(8)? + 1).unwrap_or(1);
    if bits.read(1)? != 0 {
        if *total > 2 {
            *stereo = bits.read(1)? != 0;
        }
        if *total > 6 {
            *six_channel = bits.read(1)? != 0;
        }
        let speaker_mask_enabled = bits.read(1)? != 0;
        let mask_width = if speaker_mask_enabled {
            usize::try_from(bits.read(2)? + 1).unwrap_or(1) * 4
        } else {
            0
        };
        if speaker_mask_enabled {
            bits.read(mask_width)?;
        }
        let remap_sets = usize::try_from(bits.read(3)?).unwrap_or(0);
        if remap_sets != 0 && mask_width == 0 {
            return Err(Malformed::new(bits.byte_offset(), "EXSS remap sets require a speaker mask").into());
        }
        let mut speaker_counts = Vec::with_capacity(remap_sets);
        for _ in 0..remap_sets {
            speaker_counts.push(count_speakers(bits.read(mask_width)?));
        }
        for speaker_count in speaker_counts {
            let remap_width = usize::try_from(bits.read(5)? + 1).unwrap_or(1);
            for _ in 0..speaker_count {
                let channel_mask = bits.read(remap_width)?;
                let remap_codes = usize::try_from(channel_mask.count_ones()).unwrap_or(0);
                bits.skip(
                    remap_codes
                        .checked_mul(5)
                        .ok_or(Malformed::new(bits.byte_offset(), "EXSS remap size overflow"))?,
                )?;
            }
        }
    } else {
        *stereo = false;
        *six_channel = false;
        bits.skip(3)?;
    }
    Ok(())
}

fn skip_mix_descriptor(
    bits: &mut BitReader<'_>,
    total: usize,
    stereo: bool,
    six_channel: bool,
    outputs: &[usize],
) -> Result<()> {
    bits.skip(1 + 6)?;
    if bits.read(2)? == 3 {
        bits.skip(8)?;
    } else {
        bits.skip(3)?;
    }
    let per_channel = bits.read(1)? != 0;
    let scale_count = if per_channel {
        outputs
            .iter()
            .try_fold(0_usize, |sum, count| sum.checked_add(*count))
            .ok_or(Malformed::new(bits.byte_offset(), "EXSS mix size overflow"))?
    } else {
        outputs.len()
    };
    bits.skip(
        scale_count
            .checked_mul(6)
            .ok_or(Malformed::new(bits.byte_offset(), "EXSS mix size overflow"))?,
    )?;
    let decoded = total + if six_channel { 6 } else { 0 } + if stereo { 2 } else { 0 };
    for &out_channels in outputs {
        if out_channels == 0 {
            return Err(Malformed::new(bits.byte_offset(), "empty EXSS mix layout").into());
        }
        for _ in 0..decoded {
            let map = bits.read(out_channels)?;
            let coefficients = usize::try_from(map.count_ones()).unwrap_or(0);
            bits.skip(
                coefficients
                    .checked_mul(6)
                    .ok_or(Malformed::new(bits.byte_offset(), "EXSS mix size overflow"))?,
            )?;
        }
    }
    Ok(())
}

struct BitReader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> BitReader<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn read(&mut self, width: usize) -> Result<u32> {
        if width > 32
            || self
                .position
                .checked_add(width)
                .is_none_or(|end| end > self.data.len().saturating_mul(8))
        {
            return Err(Malformed::new(self.byte_offset(), "truncated EXSS header").into());
        }
        let mut value = 0_u32;
        for _ in 0..width {
            let byte = self
                .data
                .get(self.position / 8)
                .copied()
                .ok_or(Malformed::new(self.byte_offset(), "truncated EXSS header"))?;
            let bit = (byte >> (7 - self.position % 8)) & 1;
            value = (value << 1) | u32::from(bit);
            self.position += 1;
        }
        Ok(value)
    }

    fn skip(&mut self, width: usize) -> Result<()> {
        if self
            .position
            .checked_add(width)
            .is_none_or(|end| end > self.data.len().saturating_mul(8))
        {
            return Err(Malformed::new(self.byte_offset(), "truncated EXSS header").into());
        }
        self.position += width;
        Ok(())
    }

    fn seek(&mut self, position: usize) -> Result<()> {
        if position > self.data.len().saturating_mul(8) {
            return Err(Malformed::new(self.byte_offset(), "EXSS descriptor exceeds input").into());
        }
        self.position = position;
        Ok(())
    }

    fn byte_offset(&self) -> u64 {
        u64::try_from(self.position / 8).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BitWriter(Vec<bool>);
    impl BitWriter {
        fn put(&mut self, value: u32, width: usize) {
            for bit in (0..width).rev() {
                self.0.push((value >> bit) & 1 != 0);
            }
        }
        fn patch(&mut self, start: usize, width: usize, value: u32) {
            for index in 0..width {
                self.0[start + index] = (value >> (width - index - 1)) & 1 != 0;
            }
        }
        fn bytes(mut self) -> Vec<u8> {
            while self.0.len() % 8 != 0 {
                self.0.push(false);
            }
            self.0
                .chunks(8)
                .map(|chunk| chunk.iter().fold(0_u8, |v, b| (v << 1) | u8::from(*b)))
                .collect()
        }
    }

    fn sample_with_extensions(extension_mask: Option<u16>) -> Vec<u8> {
        let mut w = BitWriter(Vec::new());
        w.put(0x6458_2025, 32);
        w.put(0, 8);
        w.put(0, 2);
        w.put(0, 1);
        w.put(0, 8); // patched header size
        w.put(0, 16); // patched frame size
        w.put(0, 1); // no static fields
        w.put(if extension_mask.is_some() { 5 } else { 0 }, 16); // asset size
        let descriptor_start = w.0.len();
        w.put(0, 9); // patched descriptor size
        w.put(0, 3); // asset index
        w.put(0, 1); // DRC
        w.put(0, 1); // dialog normalization
        if let Some(mask) = extension_mask {
            w.put(0, 2); // multi-component coding mode
            w.put(u32::from(mask), 12);
            if mask & 0x010 != 0 {
                w.put(0, 14);
                w.put(0, 1);
            }
            if mask & 0x020 != 0 {
                w.put(0, 14);
            }
            if mask & 0x040 != 0 {
                w.put(0, 14);
            }
            if mask & 0x080 != 0 {
                w.put(0, 12);
            }
            if mask & 0x100 != 0 {
                w.put(0, 14);
                w.put(0, 1);
            }
            if mask & 0x200 != 0 {
                w.put(0, 16);
                w.put(0, 1);
            }
            if mask & 0x400 != 0 {
                w.put(0, 16);
            }
            if mask & 0x800 != 0 {
                w.put(0, 16);
            }
            if mask & 0x200 != 0 {
                w.put(0, 3);
            }
        } else {
            w.put(3, 2); // auxiliary coding mode
            w.put(0, 14);
            w.put(0, 8);
            w.put(0, 1);
        }
        let descriptor_size = (w.0.len() - descriptor_start).div_ceil(8);
        let descriptor_end = descriptor_start + descriptor_size * 8;
        while w.0.len() < descriptor_end {
            w.0.push(false);
        }
        w.patch(descriptor_start, 9, u32::try_from(descriptor_size - 1).unwrap_or(0));
        let header_size = w.0.len().div_ceil(8);
        let asset_size = if extension_mask.is_some() { 6 } else { 1 };
        let frame_size = header_size + asset_size;
        w.patch(43, 8, u32::try_from(header_size - 1).unwrap_or(0));
        w.patch(51, 16, u32::try_from(frame_size - 1).unwrap_or(0));
        let mut bytes = w.bytes();
        bytes.resize(frame_size, 0);
        bytes
    }

    fn sample() -> Vec<u8> {
        sample_with_extensions(None)
    }

    #[test]
    fn parses_header_and_asset_size() {
        let parsed = parse(&sample()).expect("sample is valid");
        assert_eq!(parsed.index, 0);
        assert_eq!(parsed.frame_size, parsed.header_size + 1);
        let asset = parsed.assets.first().expect("one asset");
        assert_eq!(asset.offset, parsed.header_size);
        assert_eq!(asset.size, 1);
        assert_eq!(asset.extension_mask, 0);
    }

    #[test]
    fn parses_extension_mask_and_component_offsets_in_source_order() {
        let parsed = parse(&sample_with_extensions(Some(0x3f0))).expect("all extension components are valid");
        let asset = parsed.assets.first().expect("one asset");
        assert_eq!(asset.extension_mask, 0x3f0);
        assert_eq!(
            asset.components.iter().map(|part| part.mask).collect::<Vec<_>>(),
            [0x010, 0x020, 0x040, 0x080, 0x100, 0x200]
        );
        assert_eq!(
            asset.components.iter().map(|part| part.offset).collect::<Vec<_>>(),
            (0..6).map(|i| asset.offset + i).collect::<Vec<_>>()
        );
        assert!(asset.components.iter().all(|part| part.size == 1));
    }

    #[test]
    fn rejects_truncated_and_out_of_frame_data() {
        assert!(parse(&sample()[..5]).is_err());
        let mut bytes = sample();
        bytes[5] = 0xff;
        assert!(parse(&bytes).is_err());
    }

    /// Static fields with `npresents` and `nassets` (each 1 or 2): FFmpeg answers only one of each.
    fn with_static_fields(npresents: u32, nassets: u32) -> Vec<u8> {
        let mut w = BitWriter(Vec::new());
        w.put(0x6458_2025, 32);
        w.put(0, 8);
        w.put(0, 2); // index 0: one-bit presentation masks
        w.put(0, 1);
        w.put(31, 8); // header_size = 32 bytes
        w.put(63, 16); // frame_size = 64 bytes
        w.put(1, 1); // static fields
        w.put(0, 2 + 3); // reference clock, frame duration
        w.put(0, 1); // no timecode
        w.put(npresents - 1, 3);
        w.put(nassets - 1, 3);
        for _ in 0..npresents {
            w.put(1, 1); // active EXSS mask
        }
        for _ in 0..npresents {
            w.put(0, 8); // active asset mask
        }
        w.put(0, 1); // no mixing metadata
        for _ in 0..nassets {
            w.put(0, 16); // asset_size = 1 byte
        }
        let mut bytes = w.bytes();
        bytes.resize(64, 0);
        bytes
    }

    #[test]
    fn more_than_one_presentation_or_asset_is_refused_as_ffmpeg_refuses_it() {
        assert!(parse(&with_static_fields(2, 1)).is_err());
        assert!(parse(&with_static_fields(1, 2)).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = parse(&bytes);
        }
    }
}
