// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2018 James Almer <jamrial@gmail.com>
// Copyright (c) Stratos Contributors. Modified: AV1 configuration parser, 2026-10-25; full sequence header and colour config, 2026-10-26.
// Derived from: ffmpeg/libavformat/av1.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/av1_parse.h @ 1041abdc962f

//! AV1CodecConfigurationRecord and sequence-header parsing for MP4 AV1 tracks.

use crate::malformed::{Error, Malformed, Result};

/// Maximum AV1 codec configuration record accepted by this parser (1 MiB).
const MAX_CONFIG_BYTES: usize = 1_048_576;

/// Sequence-level fields carried by an AV1 codec configuration record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Av1Config {
    /// AV1 bitstream profile (0–2).
    pub profile: u8,
    /// AV1 level index (0–23).
    pub level: u8,
    /// AV1 tier (0 or 1).
    pub tier: u8,
    /// Coded bit depth (8, 10 or 12).
    pub bit_depth: u8,
    /// True for monochrome video.
    pub monochrome: bool,
    /// Horizontal chroma subsampling flag.
    pub chroma_subsampling_x: bool,
    /// Vertical chroma subsampling flag.
    pub chroma_subsampling_y: bool,
    /// Chroma sample position (0–3).
    pub chroma_sample_position: u8,
    /// The sequence header OBU of `configOBUs`, when the record carries one.
    pub sequence: Option<Av1SequenceHeader>,
}

/// The fields of an AV1 sequence header that `ff_av1_parse_seq_header` keeps (`AV1SequenceParameters`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Av1SequenceHeader {
    /// `seq_profile` (0–2).
    pub profile: u8,
    /// `seq_level_idx` of the first operating point.
    pub level: u8,
    /// `seq_tier` of the first operating point.
    pub tier: u8,
    /// Bit depth from `color_config` (8, 10 or 12).
    pub bit_depth: u8,
    /// `mono_chrome`.
    pub monochrome: bool,
    /// `subsampling_x`.
    pub chroma_subsampling_x: bool,
    /// `subsampling_y`.
    pub chroma_subsampling_y: bool,
    /// `chroma_sample_position` (0 unless 4:2:0).
    pub chroma_sample_position: u8,
    /// `color_description_present_flag`.
    pub color_description_present: bool,
    /// `color_primaries` (2, unspecified, without a colour description).
    pub color_primaries: u8,
    /// `transfer_characteristics` (2 without a colour description).
    pub transfer_characteristics: u8,
    /// `matrix_coefficients` (2 without a colour description).
    pub matrix_coefficients: u8,
    /// `color_range` (1 = full).
    pub color_range: u8,
    /// `operating_point_idc` of the first operating point (0 for a reduced header): non-zero means scalability layers.
    pub operating_point_idc: u16,
    /// `max_frame_width_minus_1 + 1`: the picture width when no frame overrides the size.
    pub max_frame_width: u32,
    /// `max_frame_height_minus_1 + 1`.
    pub max_frame_height: u32,
}

/// Parses an AV1CodecConfigurationRecord payload (the bytes following the `av1C` box header).
pub fn parse_av1_config_record(bytes: &[u8]) -> Result<Av1Config> {
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(malformed(MAX_CONFIG_BYTES, "AV1 config exceeds limit"));
    }
    let header = bytes
        .get(..4)
        .ok_or_else(|| malformed(bytes.len(), "truncated av1C header"))?;
    let [marker, profile_level, depth_chroma, reserved] =
        <[u8; 4]>::try_from(header).map_err(|_| malformed(0, "truncated av1C header"))?;
    if marker & 0x80 == 0 || marker & 0x7f != 1 {
        return Err(malformed(0, "invalid av1C marker or version"));
    }
    if reserved & 0xe0 != 0 {
        return Err(malformed(3, "reserved av1C bits are nonzero"));
    }

    let config = Av1Config {
        profile: profile_level >> 5,
        level: profile_level & 0x1f,
        tier: depth_chroma >> 7,
        bit_depth: 8 + (((depth_chroma >> 6) & 1) * 2) + (((depth_chroma >> 5) & 1) * 2),
        monochrome: depth_chroma & 0x10 != 0,
        chroma_subsampling_x: depth_chroma & 0x08 != 0,
        chroma_subsampling_y: depth_chroma & 0x04 != 0,
        chroma_sample_position: depth_chroma & 0x03,
        sequence: None,
    };
    if config.profile > 2 || config.level > 23 || (config.tier != 0 && config.level < 8) {
        return Err(malformed(1, "invalid av1C profile, level or tier"));
    }

    let mut offset = 4;
    let mut sequence: Option<Av1SequenceHeader> = None;
    while offset < bytes.len() {
        let (kind, payload_start, payload_end) = obu_bounds(bytes, offset)?;
        if kind == 1 {
            if sequence.is_some() || payload_start == payload_end {
                return Err(malformed(offset, "duplicate or empty sequence header"));
            }
            sequence = Some(parse_sequence_header(
                bytes
                    .get(payload_start..payload_end)
                    .ok_or_else(|| malformed(payload_start, "invalid sequence header extent"))?,
                payload_start,
            )?);
        }
        offset = payload_end;
    }

    if let Some(seq) = sequence
        && (seq.profile, seq.level, seq.tier) != (config.profile, config.level, config.tier)
    {
        return Err(malformed(1, "av1C fields disagree with sequence header"));
    }
    Ok(Av1Config { sequence, ..config })
}

/// Parses one sequence header OBU (header byte, optional extension, size field and payload) as the temporal unit of an IVF
/// frame or an `av1C` record carries it.
pub fn parse_sequence_header_obu(obu: &[u8]) -> Result<Av1SequenceHeader> {
    let (kind, start, end) = obu_bounds(obu, 0)?;
    if kind != 1 {
        return Err(malformed(0, "not a sequence header OBU"));
    }
    parse_sequence_header(
        obu.get(start..end)
            .ok_or_else(|| malformed(start, "truncated sequence header"))?,
        start,
    )
}

/// The OBUs of a temporal unit with size fields: `(type, start, end)` of each OBU including its header, at most `limit`.
pub fn obu_ranges(unit: &[u8], limit: usize) -> Result<Vec<(u8, usize, usize)>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < unit.len() && out.len() < limit {
        let (kind, _, payload_end) = obu_bounds(unit, at)?;
        out.push((kind, at, payload_end));
        at = payload_end;
    }
    Ok(out)
}

fn obu_bounds(bytes: &[u8], offset: usize) -> Result<(u8, usize, usize)> {
    let header = *bytes
        .get(offset)
        .ok_or_else(|| malformed(offset, "truncated OBU header"))?;
    if header & 0x80 != 0 || header & 1 != 0 {
        return Err(malformed(offset, "invalid OBU header"));
    }
    let kind = (header >> 3) & 0x0f;
    let extension = header & 0x04 != 0;
    let has_size = header & 0x02 != 0;
    let mut cursor = offset
        .checked_add(1)
        .ok_or_else(|| malformed(offset, "OBU offset overflow"))?;
    if extension {
        let ext = *bytes
            .get(cursor)
            .ok_or_else(|| malformed(cursor, "truncated OBU extension"))?;
        if ext & 7 != 0 {
            return Err(malformed(cursor, "reserved OBU extension bits are nonzero"));
        }
        cursor = cursor
            .checked_add(1)
            .ok_or_else(|| malformed(cursor, "OBU offset overflow"))?;
    }
    let payload_len = if has_size {
        let mut value = 0usize;
        let mut shift = 0u32;
        loop {
            if shift >= usize::BITS {
                return Err(malformed(cursor, "OBU size overflows"));
            }
            let byte = *bytes
                .get(cursor)
                .ok_or_else(|| malformed(cursor, "truncated OBU size"))?;
            cursor = cursor
                .checked_add(1)
                .ok_or_else(|| malformed(cursor, "OBU offset overflow"))?;
            let factor = 1usize
                .checked_shl(shift)
                .ok_or_else(|| malformed(cursor - 1, "OBU size overflows"))?;
            let part = usize::from(byte & 0x7f)
                .checked_mul(factor)
                .ok_or_else(|| malformed(cursor - 1, "OBU size overflows"))?;
            value = value
                .checked_add(part)
                .ok_or_else(|| malformed(cursor - 1, "OBU size overflows"))?;
            if byte & 0x80 == 0 {
                break value;
            }
            shift += 7;
        }
    } else {
        bytes.len().saturating_sub(cursor)
    };
    let end = cursor
        .checked_add(payload_len)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| malformed(cursor, "OBU payload exceeds configuration"))?;
    Ok((kind, cursor, end))
}

fn parse_sequence_header(bytes: &[u8], offset: usize) -> Result<Av1SequenceHeader> {
    // FFmpeg removes the sequence-header trailing_one_bit and trailing zeros before parsing.
    let mut bit_len = bytes
        .len()
        .checked_mul(8)
        .ok_or_else(|| malformed(offset, "sequence header too large"))?;
    while bit_len > 0 && bit_at(bytes, bit_len - 1) == Some(false) {
        bit_len -= 1;
    }
    if bit_len == 0 {
        return Err(malformed(offset, "empty sequence header"));
    }
    bit_len -= 1;
    let mut bits = Bits {
        bytes,
        bit: 0,
        end: bit_len,
        base: offset,
    };
    let profile = bits.read_u8(3)?;
    if profile > 2 {
        return Err(malformed(offset, "invalid AV1 profile"));
    }
    bits.skip(1)?; // still_picture
    let reduced = bits.flag()?;
    let mut first_idc = 0u16;
    let (level, tier) = if reduced {
        (bits.read_u8(5)?, 0)
    } else {
        let mut decoder_model_info_present = false;
        let mut buffer_delay_length = 0;
        if bits.flag()? {
            // timing_info: num_units_in_display_tick, time_scale, equal_picture_interval
            bits.skip(64)?;
            if bits.flag()? {
                bits.uvlc()?;
            }
            decoder_model_info_present = bits.flag()?;
            if decoder_model_info_present {
                buffer_delay_length = usize::from(bits.read_u8(5)?) + 1;
                bits.skip(32 + 10)?; // num_units_in_decoding_tick, two 5-bit lengths
            }
        }
        let initial_display_delay_present = bits.flag()?;
        let operating_points = bits.read_u8(5)?;
        let mut first = (0, 0);
        for index in 0..=operating_points {
            let idc = bits.read(12)?;
            if index == 0 {
                first_idc = u16::try_from(idc).unwrap_or(u16::MAX);
            }
            let level = bits.read_u8(5)?;
            let tier = if level > 7 { bits.read_u8(1)? } else { 0 };
            if decoder_model_info_present && bits.flag()? {
                // decoder_buffer_delay, encoder_buffer_delay, low_delay_mode_flag
                bits.skip(buffer_delay_length * 2 + 1)?;
            }
            if initial_display_delay_present && bits.flag()? {
                bits.skip(4)?; // initial_display_delay_minus_1
            }
            if index == 0 {
                first = (level, tier);
            }
        }
        first
    };
    let width_bits = usize::from(bits.read_u8(4)?) + 1;
    let height_bits = usize::from(bits.read_u8(4)?) + 1;
    let max_width = bits.read(width_bits)?.saturating_add(1);
    let max_height = bits.read(height_bits)?.saturating_add(1);
    if !reduced && bits.flag()? {
        bits.skip(7)?; // delta_frame_id_length_minus_2, additional_frame_id_length_minus_1
    }
    bits.skip(3)?; // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter
    if !reduced {
        bits.skip(4)?; // enable_interintra_compound, enable_masked_compound, enable_warped_motion, enable_dual_filter
        let enable_order_hint = bits.flag()?;
        if enable_order_hint {
            bits.skip(2)?; // enable_jnt_comp, enable_ref_frame_mvs
        }
        // seq_choose_screen_content_tools, else seq_force_screen_content_tools
        let force_screen_content_tools = bits.flag()? || bits.flag()?;
        if force_screen_content_tools && !bits.flag()? {
            bits.skip(1)?; // seq_force_integer_mv
        }
        if enable_order_hint {
            bits.skip(3)?; // order_hint_bits_minus_1
        }
    }
    bits.skip(3)?; // enable_superres, enable_cdef, enable_restoration
    let mut sequence = parse_color_config(&mut bits, profile, level, tier)?;
    sequence.operating_point_idc = first_idc;
    sequence.max_frame_width = max_width;
    sequence.max_frame_height = max_height;
    bits.skip(1)?; // film_grain_params_present
    if bits.remaining() != 0 {
        return Err(malformed(bits.offset(), "trailing bits in sequence header"));
    }
    Ok(sequence)
}

/// `parse_color_config` of `av1.c`.
fn parse_color_config(bits: &mut Bits<'_>, profile: u8, level: u8, tier: u8) -> Result<Av1SequenceHeader> {
    let high_bitdepth = bits.flag()?;
    let twelve_bit = profile == 2 && high_bitdepth && bits.flag()?;
    let bit_depth = match (high_bitdepth, twelve_bit) {
        (_, true) => 12,
        (true, false) => 10,
        (false, false) => 8,
    };
    let monochrome = profile != 1 && bits.flag()?;
    let color_description_present = bits.flag()?;
    // AVCOL_PRI_UNSPECIFIED, AVCOL_TRC_UNSPECIFIED, AVCOL_SPC_UNSPECIFIED
    let (color_primaries, transfer_characteristics, matrix_coefficients) = if color_description_present {
        (bits.read_u8(8)?, bits.read_u8(8)?, bits.read_u8(8)?)
    } else {
        (2, 2, 2)
    };
    let mut sequence = Av1SequenceHeader {
        profile,
        level,
        tier,
        bit_depth,
        monochrome,
        chroma_subsampling_x: false,
        chroma_subsampling_y: false,
        chroma_sample_position: 0,
        color_description_present,
        color_primaries,
        transfer_characteristics,
        matrix_coefficients,
        color_range: 0,
        operating_point_idc: 0,
        max_frame_width: 0,
        max_frame_height: 0,
    };
    if monochrome {
        sequence.color_range = bits.read_u8(1)?;
        sequence.chroma_subsampling_x = true;
        sequence.chroma_subsampling_y = true;
        return Ok(sequence);
    }
    // BT.709 primaries, sRGB transfer and RGB matrix: 4:4:4 without a range bit.
    if (color_primaries, transfer_characteristics, matrix_coefficients) == (1, 13, 0) {
        bits.skip(1)?; // separate_uv_delta_q
        return Ok(sequence);
    }
    sequence.color_range = bits.read_u8(1)?;
    let (x, y) = match profile {
        0 => (true, true),
        1 => (false, false),
        _ if twelve_bit => {
            let x = bits.flag()?;
            (x, x && bits.flag()?)
        }
        _ => (true, false),
    };
    sequence.chroma_subsampling_x = x;
    sequence.chroma_subsampling_y = y;
    if x && y {
        sequence.chroma_sample_position = bits.read_u8(2)?;
    }
    bits.skip(1)?; // separate_uv_delta_q
    Ok(sequence)
}

struct Bits<'a> {
    bytes: &'a [u8],
    bit: usize,
    end: usize,
    base: usize,
}

impl Bits<'_> {
    fn read(&mut self, count: usize) -> Result<u32> {
        if count > 32 || count > self.remaining() {
            return Err(malformed(self.offset(), "truncated sequence header"));
        }
        let mut value = 0;
        for _ in 0..count {
            let byte = self.bytes.get(self.bit / 8).copied().unwrap_or(0);
            value = (value << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        Ok(value)
    }

    fn read_u8(&mut self, count: usize) -> Result<u8> {
        let value = self.read(count)?;
        u8::try_from(value).map_err(|_| malformed(self.offset(), "sequence header field too wide"))
    }

    fn flag(&mut self) -> Result<bool> {
        Ok(self.read(1)? != 0)
    }

    fn skip(&mut self, count: usize) -> Result<()> {
        if count > self.remaining() {
            return Err(malformed(self.offset(), "truncated sequence header"));
        }
        self.bit += count;
        Ok(())
    }

    fn uvlc(&mut self) -> Result<u32> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros == 32 {
                return Ok(u32::MAX);
            }
        }
        let suffix = self.read(zeros)?;
        Ok(((1u32 << zeros) - 1) + suffix)
    }

    fn remaining(&self) -> usize {
        self.end.saturating_sub(self.bit)
    }

    fn offset(&self) -> usize {
        self.base.saturating_add(self.bit / 8)
    }
}

fn bit_at(bytes: &[u8], bit: usize) -> Option<bool> {
    bytes.get(bit / 8).map(|byte| (byte >> (7 - bit % 8)) & 1 != 0)
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Generated MP4's `av1C` box begins at byte 547, is 25 bytes, and has a 17-byte payload.
    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/av1/av1_main_8bit_420.mp4");

    fn fixture_record() -> &'static [u8] {
        FIXTURE.get(551..568).unwrap_or(&[])
    }

    #[test]
    fn generated_mp4_av1c_matches_ffprobe() {
        let config = parse_av1_config_record(fixture_record()).expect("generated av1C should parse");
        assert_eq!((config.profile, config.level, config.bit_depth), (0, 0, 8)); // FFprobe Main, level 0, yuv420p
        assert_eq!(
            (
                config.chroma_subsampling_x,
                config.chroma_subsampling_y,
                config.monochrome
            ),
            (true, true, false)
        );
        assert!(parse_av1_config_record(&[]).is_err());
        let mut bad = fixture_record().to_vec();
        bad.truncate(7);
        assert!(parse_av1_config_record(&bad).is_err());
        bad = fixture_record().to_vec();
        bad[0] = 0;
        assert!(parse_av1_config_record(&bad).is_err());
    }

    /// Packs `(value, width)` fields into bytes, then the trailing one bit `get_obu_bit_length` removes.
    fn pack(fields: &[(u32, usize)]) -> Vec<u8> {
        let mut bits: Vec<bool> = fields
            .iter()
            .flat_map(|&(value, width)| (0..width).rev().map(move |i| (value >> i) & 1 != 0))
            .collect();
        bits.push(true);
        bits.chunks(8)
            .map(|chunk| {
                chunk
                    .iter()
                    .enumerate()
                    .fold(0u8, |byte, (i, &bit)| byte | (u8::from(bit) << (7 - i)))
            })
            .collect()
    }

    #[test]
    fn sequence_header_with_two_operating_points_reads_the_first_level_and_colours() {
        // Level 8 with the high tier on operating point 0, level 4 on point 1, initial display delay on both,
        // BT.2020 PQ full range: the fields of `parse_sequence_header`/`parse_color_config` in av1.c's order.
        let header = pack(&[
            (0, 3),      // seq_profile
            (0, 1),      // still_picture
            (0, 1),      // reduced_still_picture_header
            (0, 1),      // timing_info_present_flag
            (1, 1),      // initial_display_delay_present_flag
            (1, 5),      // operating_points_cnt_minus_1
            (0, 12),     // operating_point_idc[0]
            (8, 5),      // seq_level_idx[0]
            (1, 1),      // seq_tier[0]
            (1, 1),      // initial_display_delay_present_for_this_op[0]
            (9, 4),      // initial_display_delay_minus_1[0]
            (0x101, 12), // operating_point_idc[1]
            (4, 5),      // seq_level_idx[1]
            (0, 1),      // initial_display_delay_present_for_this_op[1]
            (5, 4),      // frame_width_bits_minus_1
            (5, 4),      // frame_height_bits_minus_1
            (63, 6),     // max_frame_width_minus_1
            (35, 6),     // max_frame_height_minus_1
            (0, 1),      // frame_id_numbers_present_flag
            (0, 3),      // use_128x128_superblock, enable_filter_intra, enable_intra_edge_filter
            (0, 4),      // interintra, masked, warped, dual filter
            (1, 1),      // enable_order_hint
            (0, 2),      // enable_jnt_comp, enable_ref_frame_mvs
            (1, 1),      // seq_choose_screen_content_tools
            (1, 1),      // seq_choose_integer_mv
            (6, 3),      // order_hint_bits_minus_1
            (0, 3),      // enable_superres, enable_cdef, enable_restoration
            (1, 1),      // high_bitdepth
            (0, 1),      // mono_chrome
            (1, 1),      // color_description_present_flag
            (9, 8),      // color_primaries
            (16, 8),     // transfer_characteristics
            (9, 8),      // matrix_coefficients
            (1, 1),      // color_range
            (2, 2),      // chroma_sample_position
            (0, 1),      // separate_uv_delta_q
            (0, 1),      // film_grain_params_present
        ]);
        let size = u8::try_from(header.len()).expect("short header");
        let mut record = vec![0x81, 0x08, 0xcc, 0x00, 0x0a, size];
        record.extend_from_slice(&header);
        let config = parse_av1_config_record(&record).expect("valid record");
        let seq = config.sequence.expect("sequence header");
        assert_eq!((seq.profile, seq.level, seq.tier, seq.bit_depth), (0, 8, 1, 10));
        assert_eq!(
            (
                seq.color_primaries,
                seq.transfer_characteristics,
                seq.matrix_coefficients,
                seq.color_range
            ),
            (9, 16, 9, 1)
        );
        assert_eq!(
            (
                seq.chroma_subsampling_x,
                seq.chroma_subsampling_y,
                seq.chroma_sample_position
            ),
            (true, true, 2)
        );
        // One bit more or less than the header holds is refused.
        let mut short = record.clone();
        short.truncate(record.len() - 1);
        if let Some(size) = short.get_mut(5) {
            *size -= 1;
        }
        assert!(parse_av1_config_record(&short).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_config_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse_av1_config_record(&bytes);
        }
    }
}
