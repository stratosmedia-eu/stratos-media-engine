// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2012 - 2013 Guillaume Martres
// Copyright (C) 2012 - 2013 Mickael Raulet
// Copyright (C) 2012 - 2013 Gildas Cocherel
// Copyright (C) 2013 Vittorio Giovara
// Copyright (c) Stratos Contributors. Modified: ported to Rust (the fields of the SPS up to the VUI's frame/field flags,
// with a bounded bit reader), 2026-10-24; aligned end-of-SPS overread, coded frame dimensions/conformance window and
// VPS validation in `hvcC` with `ff_hevc_parse_sps` and `ff_hevc_decode_extradata`, 2026-10-27; shared
// `extract_nal` and `nal_size_bits` (`PROBE-09`), 2026-11-14.
// Derived from: ffmpeg/libavcodec/hevc/ps.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/hevc/parse.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h2645_parse.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/imgutils.c @ 1041abdc962f

//! The HEVC sequence parameter set up to the video usability information: what ffprobe prints as
//! `coded_width`, `coded_height`, `has_b_frames`, `chroma_location`, `sample_aspect_ratio`, `display_aspect_ratio`, the
//! four colour fields and `field_order` comes from here (the decoder's `export_stream_params` in `hevcdec.c` copies them
//! from the SPS). The fields are read with FFmpeg's checked `GetBitContext` (`Bits::ffmpeg`), checking the full SPS
//! syntax through the VUI and SPS extension flags, the coded frame dimensions (`av_image_check_size`, CTB alignment and
//! transform hierarchy limits), the conformance/display windows (`read_window`), and end-of-SPS overread
//! (`get_bits_left < 0`, `libavcodec/hevc/ps.c:1674`). The NAL unit is cut at [`MAX_SPS_BYTES`], extracted as
//! `ff_h2645_extract_rbsp` extracts it (`extract_nal`, `nal_size_bits`), every bad or cut SPS is an [`SpsError`]
//! (FFmpeg refuses the same ones), and nothing recurses.

use crate::h264_sps::{Bits, SpsError, Vui, common_vui};
pub use crate::nal_split::MAX_SPS_BYTES;
use crate::nal_split::{extract_nal, nal_size_bits};

/// `HEVC_MAX_SUB_LAYERS` (`libavcodec/hevc/hevc.h:69`).
const MAX_SUB_LAYERS: u32 = 7;
/// `HEVC_MAX_VPS_COUNT` (`libavcodec/hevc/hevc.h:72`).
const MAX_VPS_COUNT: usize = 16;
/// The most short-term reference picture sets an SPS may carry (`HEVC_MAX_SHORT_TERM_REF_PIC_SETS`).
const MAX_SHORT_TERM_RPS: u32 = 64;
/// The most long-term reference pictures an SPS may list (`HEVC_MAX_LONG_TERM_REF_PICS`).
const MAX_LONG_TERM_REF_PICS: u32 = 32;
/// The most references in one short-term set (`HEVC_MAX_REFS`).
const MAX_REFS: u32 = 16;
/// `HEVC_MAX_DPB_SIZE` (`libavcodec/hevc/hevc.h:60`).
const MAX_DPB_SIZE: u32 = 16;
/// `HEVC_MAX_LOG2_CTB_SIZE` (`libavcodec/hevc/hevc.h:99`).
const MAX_LOG2_CTB_SIZE: u32 = 6;
/// `HEVC_MAX_PALETTE_PREDICTOR_SIZE` (`libavcodec/hevc/hevc.h:106`).
const MAX_PALETTE_PREDICTOR_SIZE: u32 = 128;

/// `ff_hevc_sub_width_c` (`libavcodec/hevc/ps.c:47`).
const SUB_WIDTH_C: [u64; 4] = [1, 2, 2, 1];
/// `ff_hevc_sub_height_c` (`libavcodec/hevc/ps.c:53`).
const SUB_HEIGHT_C: [u64; 4] = [1, 2, 1, 1];

/// What of an HEVC SPS ffprobe's fields need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sps {
    /// `chroma_format_idc` (0 monochrome, 1 4:2:0, 2 4:2:2, 3 4:4:4; 0 also for separate colour planes).
    pub chroma_format_idc: u32,
    /// `pic_width_in_luma_samples` (ffprobe's `coded_width`).
    pub width: u32,
    /// `pic_height_in_luma_samples` (ffprobe's `coded_height`).
    pub height: u32,
    /// Visible width and height after the conformance window.
    pub display_size: (u32, u32),
    /// general_profile_idc from the SPS.
    pub profile: u32,
    /// general_level_idc from the SPS.
    pub level: u32,
    /// The luma bit depth.
    pub bit_depth: u32,
    /// `sps_max_num_reorder_pics` of the highest sub-layer (ffprobe's `has_b_frames`).
    pub num_reorder_pics: u32,
    /// The VUI, when the SPS has one (the common part plus the two picture structure flags).
    pub vui: Option<HevcVui>,
}

/// The values of the VUI that ffprobe's fields depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HevcVui {
    /// The parts shared with H.264 (aspect ratio, signal type, colour, chroma location).
    pub common: Vui,
    /// `field_seq_flag`: the pictures are fields.
    pub field_seq: bool,
    /// `frame_field_info_present_flag`: picture timing SEI carries `pic_struct`.
    pub frame_field_info_present: bool,
    /// Minimum spatial segmentation from the optional VUI restriction.
    pub min_spatial_segmentation_idc: Option<u32>,
}

#[derive(Clone)]
struct DecodedVps {
    max_sub_layers: u32,
    raw_rbsp: Vec<u8>,
}

/// `hevc_parse_nal_header` (`libavcodec/h2645_parse.c:427-446`): checks `forbidden_zero_bit == 0`, reads the 6-bit
/// `nal_unit_type`, 6-bit `nuh_layer_id` (`<= 62`, `hevc_decode_nal_units` at `libavcodec/hevc/parse.c:50`), and 3-bit
/// `nuh_temporal_id_plus1 != 0`.
fn parse_nal_header(bits: &mut Bits<'_>) -> Result<(u32, u32), SpsError> {
    if bits.bit()? != 0 {
        return Err(SpsError("forbidden_zero_bit non-zero"));
    }
    let nal_type = bits.bits(6)?;
    let nuh_layer_id = bits.bits(6)?;
    let temporal_id_plus1 = bits.bits(3)?;
    if temporal_id_plus1 == 0 || nuh_layer_id > 62 {
        return Err(SpsError("invalid HEVC NAL header"));
    }
    Ok((nal_type, nuh_layer_id))
}

/// `av_image_check_size2` (`libavutil/imgutils.c:289-321`) for `AV_PIX_FMT_NONE`: checks that `width` and `height` are
/// positive, fit in `i32`, and `8 * width + 1024` times `height + 128` fits below `i32::MAX`.
fn check_image_size(width: u32, height: u32) -> bool {
    let max_i32 = i32::MAX as u32;
    let max_i32_u64 = u64::from(max_i32);
    let stride = 8u64.saturating_mul(u64::from(width)).saturating_add(1024);
    width > 0
        && height > 0
        && width <= max_i32
        && height <= max_i32
        && stride < max_i32_u64
        && stride.saturating_mul(u64::from(height).saturating_add(128)) < max_i32_u64
}

/// `read_window` (`libavcodec/hevc/ps.c:65-86`): reads the four `ue_golomb_long` conformance/display window offsets,
/// multiplies them by `SubWidthC` / `SubHeightC`, and refuses `left + right >= width` or `top + bottom >= height`.
fn check_window(bits: &mut Bits<'_>, chroma_format_idc: u32, width: u32, height: u32) -> Result<(u32, u32), SpsError> {
    let idx = usize::try_from(chroma_format_idc).unwrap_or(0);
    let horiz = SUB_WIDTH_C.get(idx).copied().unwrap_or(1);
    let vert = SUB_HEIGHT_C.get(idx).copied().unwrap_or(1);
    let left = u64::from(bits.ue_long()?) * horiz;
    let right = u64::from(bits.ue_long()?) * horiz;
    let top = u64::from(bits.ue_long()?) * vert;
    let bottom = u64::from(bits.ue_long()?) * vert;
    if left.saturating_add(right) >= u64::from(width) || top.saturating_add(bottom) >= u64::from(height) {
        return Err(SpsError("conformance window offsets out of range"));
    }
    Ok((width - (left + right) as u32, height - (top + bottom) as u32))
}

/// `decode_sublayer_hrd` and `decode_hrd` (`libavcodec/hevc/ps.c:382-466`): consumes HRD parameters in a VPS or VUI,
/// refusing `cpb_cnt_minus1 > 31` (`ps.c:452`).
fn skip_hrd(bits: &mut Bits<'_>, common_inf_present: bool, max_sub_layers: u32) -> Result<(), SpsError> {
    let (mut nal_present, mut vcl_present, mut subpic_present) = (false, false, false);
    if common_inf_present {
        nal_present = bits.bit()? == 1;
        vcl_present = bits.bit()? == 1;
        if nal_present || vcl_present {
            subpic_present = bits.bit()? == 1;
            if subpic_present {
                bits.skip(19)?;
            }
            bits.skip(8 + if subpic_present { 4 } else { 0 } + 15)?;
        }
    }
    for _ in 0..max_sub_layers {
        let fixed_general = bits.bit()? == 1;
        let fixed_cvs = !fixed_general && bits.bit()? == 1;
        let low_delay = if fixed_general || fixed_cvs {
            bits.ue_long()?;
            false
        } else {
            bits.bit()? == 1
        };
        let mut cpb_cnt_minus1 = 0u32;
        if !low_delay {
            cpb_cnt_minus1 = bits.ue_long()?;
            if cpb_cnt_minus1 > 31 {
                return Err(SpsError("nb_cpb invalid"));
            }
        }
        for present in [nal_present, vcl_present] {
            if present {
                for _ in 0..=cpb_cnt_minus1 {
                    bits.ue_long()?;
                    bits.ue_long()?;
                    if subpic_present {
                        bits.ue_long()?;
                        bits.ue_long()?;
                    }
                    bits.skip(1)?;
                }
            }
        }
    }
    Ok(())
}

/// `ff_hevc_decode_nal_vps` (`libavcodec/hevc/ps.c:782-940`): validates a VPS NAL unit in `hvcC` extradata and records
/// its `vps_max_sub_layers` in `vps_list[vps_id]`.
fn decode_nal_vps(
    raw: &[u8],
    extract_length: usize,
    vps_list: &mut [Option<DecodedVps>; MAX_VPS_COUNT],
) -> Result<(), SpsError> {
    let (data, nal_bytes, _) = extract_nal(raw, extract_length.min(MAX_SPS_BYTES));
    let end = nal_size_bits(&data, nal_bytes, 2, true);
    if nal_bytes == 0 || end == 0 {
        return Err(SpsError("empty VPS"));
    }
    let mut bits = Bits::ffmpeg(&data, end);
    let (nal_type, _) = parse_nal_header(&mut bits)?;
    if nal_type != 32 {
        return Err(SpsError("not a VPS NAL unit"));
    }
    let vps_id = usize::try_from(bits.bits(4)?).unwrap_or(MAX_VPS_COUNT);
    let raw_bytes = end.div_ceil(8);
    let raw_slice = data.get(..raw_bytes).unwrap_or(&data);
    if vps_list
        .get(vps_id)
        .is_some_and(|slot| slot.as_ref().is_some_and(|existing| existing.raw_rbsp == raw_slice))
    {
        return Ok(());
    }
    // `ps.c:808-812`: `vps_base_layer_internal_flag` and `vps_base_layer_available_flag` must both be 1.
    if bits.bits(2)? != 3 {
        return Err(SpsError("vps_base_layer_internal/available not set"));
    }
    let _vps_max_layers = bits.bits(6)? + 1;
    let vps_max_sub_layers = bits.bits(3)? + 1;
    bits.skip(1)?; // vps_temporal_id_nesting_flag
    // `ps.c:819-828`: `vps_reserved_ffff_16bits == 0xffff` and `vps_max_sub_layers <= HEVC_MAX_SUB_LAYERS`.
    if bits.bits(16)? != 0xffff || vps_max_sub_layers > MAX_SUB_LAYERS {
        return Err(SpsError("invalid VPS header"));
    }
    read_ptl(&mut bits, vps_max_sub_layers)?;

    let sublayer_ordering_info = bits.bit()? == 1;
    let start = if sublayer_ordering_info {
        0
    } else {
        vps_max_sub_layers - 1
    };
    for _ in start..vps_max_sub_layers {
        let max_buf = bits.ue_long()?.wrapping_add(1);
        bits.ue_long()?;
        bits.ue_long()?;
        if !(1..=MAX_DPB_SIZE).contains(&max_buf) {
            return Err(SpsError("vps_max_dec_pic_buffering out of range"));
        }
    }

    let max_layer_id = bits.bits(6)?;
    let num_layer_sets = bits.ue_long()?.wrapping_add(1);
    if !(1..=1024).contains(&num_layer_sets)
        || i64::from(num_layer_sets - 1) * i64::from(max_layer_id + 1) > bits.left()
    {
        return Err(SpsError("too many layer_id_included_flags in VPS"));
    }
    bits.skip(usize::try_from((num_layer_sets - 1) * (max_layer_id + 1)).unwrap_or(0))?;

    if bits.bit()? == 1 {
        bits.bits(32)?;
        bits.bits(32)?;
        if bits.bit()? == 1 {
            bits.ue_long()?;
        }
        let num_hrd = bits.ue_long()?;
        if num_hrd > num_layer_sets {
            return Err(SpsError("vps_num_hrd_parameters invalid"));
        }
        for i in 0..num_hrd {
            bits.ue_long()?;
            let common_inf = i == 0 || bits.bit()? == 1;
            let _ = skip_hrd(&mut bits, common_inf, vps_max_sub_layers);
        }
    }
    bits.skip(1)?; // vps_extension_flag
    if bits.left() < 0 && vps_list.get(vps_id).is_some_and(Option::is_some) {
        return Err(SpsError("overread VPS when overwriting existing VPS"));
    }
    if let Some(slot) = vps_list.get_mut(vps_id) {
        *slot = Some(DecodedVps {
            max_sub_layers: vps_max_sub_layers,
            raw_rbsp: raw_slice.to_vec(),
        });
    }
    Ok(())
}

/// The first SPS (NAL unit type 33) of an `hvcC` record, when the record has exactly one.
///
/// # Errors
///
/// [`SpsError`] when the record is cut short or its SPS is refused (`ff_hevc_decode_extradata`,
/// `libavcodec/hevc/parse.c:79-146`).
pub fn sps_of_hvcc(record: &[u8]) -> Result<Option<Sps>, SpsError> {
    let b0 = *record.first().ok_or(SpsError("hvcC cut short"))?;
    let b1 = *record.get(1).ok_or(SpsError("hvcC cut short"))?;
    let b2 = *record.get(2).ok_or(SpsError("hvcC cut short"))?;
    // `libavcodec/hevc/parse.c:96`: `extradata[0] == 1 || (extradata[0] == 0 && (extradata[1] || extradata[2] > 1))`
    // distinguishes `hvcC` from Annex-B extradata (`00 00 01` / `00 00 00 01`).
    if !(b0 == 1 || (b0 == 0 && (b1 != 0 || b2 > 1))) {
        return Err(SpsError("invalid hvcC configurationVersion"));
    }
    let arrays = *record.get(22).ok_or(SpsError("hvcC cut short"))?;
    let mut at = 23usize;
    let mut vps_list: [Option<DecodedVps>; MAX_VPS_COUNT] = std::array::from_fn(|_| None);
    let mut sps_list: [Option<Sps>; MAX_VPS_COUNT] = std::array::from_fn(|_| None);
    let mut saw_sps = false;

    for _ in 0..arrays {
        // The array's type only says that an SPS was announced (a record that announces one and decodes none is refused);
        // `ff_hevc_decode_extradata` hands every NAL unit to `hevc_decode_nal_units`, which dispatches by the NAL unit's
        // own header (`parse.c:116-127`, `parse.c:24-77`).
        let announces_sps = record.get(at).is_some_and(|b| b & 0x3F == 33);
        let count = record
            .get(at + 1..at + 3)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_be_bytes)
            .ok_or(SpsError("hvcC cut short"))?;
        at += 3;
        for _ in 0..count {
            let length = record
                .get(at..at + 2)
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map(|b| usize::from(u16::from_be_bytes(b)))
                .ok_or(SpsError("hvcC cut short"))?;
            let nal = record.get(at + 2..at + 2 + length).ok_or(SpsError("hvcC cut short"))?;
            let raw = record.get(at + 2..).unwrap_or_default();
            at += 2 + length;
            saw_sps |= announces_sps;
            let (Some(&b0), Some(&b1)) = (nal.first(), nal.get(1)) else {
                continue;
            };
            // `nuh_layer_id` 63 is never a parameter set of ours (`ff_h2645_packet_split` drops it).
            if ((b0 & 1) << 5 | b1 >> 3) == 63 {
                continue;
            }
            match (b0 >> 1) & 0x3F {
                // A failed VPS or SPS is logged and skipped (`parse.c:99` returns 0 without `AV_EF_EXPLODE`).
                32 => {
                    let _ = decode_nal_vps(raw, length, &mut vps_list);
                }
                33 => {
                    saw_sps = true;
                    if let Ok((id, sps)) = parse_sps_nal_internal(raw, length, Some(&vps_list))
                        && let Some(slot) = sps_list.get_mut(id)
                    {
                        *slot = Some(sps);
                    }
                }
                _ => {}
            }
        }
    }
    let mut decoded = sps_list.into_iter().flatten();
    match (decoded.next(), decoded.next()) {
        (None, _) if saw_sps => Err(SpsError("SPS in hvcC failed decoding")),
        (Some(only), None) => Ok(Some(only)),
        _ => Ok(None),
    }
}

/// Skips a `profile_tier_level` structure (`decode_profile_tier_level` and `parse_ptl`, `libavcodec/hevc/ps.c:261-380`):
/// checks `get_bits_left` before the 88-bit general PTL, the 8-bit level + optional 16-bit sublayer flags, and each
/// present 88-bit sublayer profile / 8-bit sublayer level.
fn read_ptl(bits: &mut Bits<'_>, max_sub_layers: u32) -> Result<(u32, u32), SpsError> {
    if bits.left() < 88 {
        return Err(SpsError("PTL information too short"));
    }
    bits.skip(3)?;
    let general_profile = bits.bits(5)?;
    bits.skip(80)?;
    let min_bits = 8 + if max_sub_layers > 1 { 16 } else { 0 };
    if bits.left() < min_bits {
        return Err(SpsError("PTL information too short"));
    }
    let general_level = bits.bits(8)?;
    let lower = usize::try_from(max_sub_layers.saturating_sub(1)).map_err(|_| SpsError("sub-layers"))?;
    let mut flags = Vec::with_capacity(lower);
    for _ in 0..lower {
        flags.push((bits.bit()? == 1, bits.bit()? == 1));
    }
    if lower > 0 {
        bits.skip(2 * (8 - lower))?; // reserved_zero_2bits
    }
    for (profile, level) in flags {
        if profile {
            if bits.left() < 88 {
                return Err(SpsError("PTL information too short"));
            }
            bits.skip(88)?;
        }
        if level {
            if bits.left() < 8 {
                return Err(SpsError("not enough data for sublayer level_idc"));
            }
            bits.skip(8)?;
        }
    }
    Ok((general_profile, general_level))
}

/// Skips `scaling_list_data` (`libavcodec/hevc/ps.c:1094-1169`).
fn skip_scaling_lists(bits: &mut Bits<'_>) -> Result<(), SpsError> {
    for size_id in 0..4 {
        let mut matrix_id = 0u64;
        while matrix_id < 6 {
            if bits.bit()? == 0 {
                let delta = bits.ue_long()?;
                let step = if size_id == 3 { 3 } else { 1 };
                if delta != 0 && matrix_id < u64::from(delta) * step {
                    return Err(SpsError("invalid delta in scaling list data"));
                }
            } else {
                if size_id > 1 {
                    let dc = bits.se()?;
                    if !(-7..=247).contains(&dc) {
                        return Err(SpsError("invalid scaling list DC"));
                    }
                }
                for _ in 0..64.min(1usize << (4 + (size_id << 1))) {
                    bits.se()?;
                }
            }
            matrix_id += if size_id == 3 { 3 } else { 1 };
        }
    }
    Ok(())
}

/// Reads an SPS NAL unit (with its two-byte header).
///
/// # Errors
///
/// [`SpsError`] for a cut or refused SPS.
pub fn parse_sps_nal(nal: &[u8]) -> Result<Sps, SpsError> {
    parse_sps_nal_internal(nal, nal.len(), None).map(|(_, sps)| sps)
}

/// Port of `ff_hevc_decode_nal_sps` and `ff_hevc_parse_sps` (`libavcodec/hevc/ps.c:1220-1748`).
fn parse_sps_nal_internal(
    raw: &[u8],
    extract_length: usize,
    vps_list: Option<&[Option<DecodedVps>; MAX_VPS_COUNT]>,
) -> Result<(usize, Sps), SpsError> {
    let (data, nal_bytes, _) = extract_nal(raw, extract_length.min(MAX_SPS_BYTES));
    let end = nal_size_bits(&data, nal_bytes, 2, true);
    if nal_bytes == 0 || end == 0 {
        return Err(SpsError("empty SPS"));
    }
    let mut bits = Bits::ffmpeg(&data, end);
    let (nal_type, nuh_layer_id) = parse_nal_header(&mut bits)?;
    if nal_type != 33 {
        return Err(SpsError("not an SPS NAL unit"));
    }

    let vps_id = usize::try_from(bits.bits(4)?).unwrap_or(MAX_VPS_COUNT);
    // `ps.c:1234-1239`: in `hvcC` extradata, `vps_list[sps->vps_id]` must exist.
    let vps_max_sub_layers = if let Some(list) = vps_list {
        list.get(vps_id)
            .and_then(Option::as_ref)
            .ok_or(SpsError("VPS does not exist"))?
            .max_sub_layers
    } else {
        MAX_SUB_LAYERS
    };

    let max_sub_layers = bits.bits(3)? + 1;
    // `ps.c:1244-1255`: refuse multi-layer extension SPS (`nuh_layer_id > 0 && max_sub_layers == 8`) or
    // `max_sub_layers > vps_max_sub_layers`.
    if (nuh_layer_id > 0 && max_sub_layers == MAX_SUB_LAYERS + 1) || max_sub_layers > vps_max_sub_layers {
        return Err(SpsError("sps_max_sub_layers out of range"));
    }
    bits.skip(1)?; // sps_temporal_id_nesting_flag
    let (profile, level) = read_ptl(&mut bits, max_sub_layers)?;

    let sps_id = usize::try_from(bits.ue_long()?).unwrap_or(MAX_VPS_COUNT);
    if sps_id >= MAX_VPS_COUNT {
        return Err(SpsError("SPS id out of range"));
    }
    let mut chroma_format_idc = bits.ue_long()?;
    if chroma_format_idc > 3 {
        return Err(SpsError("chroma_format_idc out of range"));
    }
    if chroma_format_idc == 3 && bits.bit()? == 1 {
        chroma_format_idc = 0; // separate_colour_plane_flag
    }

    let width = bits.ue_long()?;
    let height = bits.ue_long()?;
    // `ps.c:1286`: `av_image_check_size(sps->width, sps->height, 0, avctx)`.
    if !check_image_size(width, height) {
        return Err(SpsError("picture size out of range"));
    }
    // `ps.c:1291-1295`: `pic_conformance_flag` -> `read_window`.
    let display_size = if bits.bit()? == 1 {
        check_window(&mut bits, chroma_format_idc, width, height)?
    } else {
        (width, height)
    };

    // `ps.c:1297-1324`: `bit_depth_luma_minus8` and `bit_depth_chroma_minus8` via `get_ue_golomb_31`, must be in
    // `{8, 9, 10, 12}` (`map_pixel_format`) and match when `chroma_format_idc != 0`.
    let bit_depth = bits.ue31()? + 8;
    let bit_depth_chroma = bits.ue31()? + 8;
    if bit_depth > 16
        || bit_depth_chroma > 16
        || (chroma_format_idc != 0 && bit_depth_chroma != bit_depth)
        || !matches!(bit_depth, 8 | 9 | 10 | 12)
    {
        return Err(SpsError("luma or chroma bit depth out of range"));
    }

    let log2_max_poc_lsb = bits.ue_long()?.wrapping_add(4);
    if log2_max_poc_lsb > 16 {
        return Err(SpsError("log2_max_pic_order_cnt_lsb out of range"));
    }

    let sublayer_ordering_info = bits.bit()? == 1;
    let start = if sublayer_ordering_info { 0 } else { max_sub_layers - 1 };
    let mut num_reorder_pics = 0;
    for _ in start..max_sub_layers {
        let max_dec_pic_buffering = bits.ue_long()?.wrapping_add(1);
        num_reorder_pics = bits.ue_long()?;
        bits.ue_long()?; // sps_max_latency_increase_plus1
        if !(1..=MAX_DPB_SIZE).contains(&max_dec_pic_buffering) {
            return Err(SpsError("sps_max_dec_pic_buffering_minus1 out of range"));
        }
        if num_reorder_pics > max_dec_pic_buffering - 1 && num_reorder_pics > MAX_DPB_SIZE - 1 {
            return Err(SpsError("sps_max_num_reorder_pics out of range"));
        }
    }

    let log2_min_cb = bits.ue_long()?.wrapping_add(3);
    let diff_cb = bits.ue_long()?;
    let log2_min_tb = bits.ue_long()?.wrapping_add(2);
    let diff_tb = bits.ue_long()?;
    if !(3..=30).contains(&log2_min_cb) || diff_cb > 30 || log2_min_tb >= log2_min_cb || log2_min_tb < 2 || diff_tb > 30
    {
        return Err(SpsError("coding or transform block size out of range"));
    }
    let max_trafo_depth_inter = bits.ue_long()?;
    let max_trafo_depth_intra = bits.ue_long()?;

    if bits.bit()? == 1 && bits.bit()? == 1 {
        skip_scaling_lists(&mut bits)?; // scaling_list_enabled_flag, sps_scaling_list_data_present_flag
    }
    bits.skip(2)?; // amp_enabled_flag, sample_adaptive_offset_enabled_flag
    if bits.bit()? == 1 {
        // pcm_enabled_flag: two bit depths, two block sizes, the loop filter flag
        let (luma, chroma) = (bits.bits(4)? + 1, bits.bits(4)? + 1);
        bits.ue_long()?;
        bits.ue_long()?;
        if luma.max(chroma) > bit_depth {
            return Err(SpsError("PCM bit depth above the bit depth"));
        }
        bits.skip(1)?;
    }

    let sets = bits.ue_long()?;
    if sets > MAX_SHORT_TERM_RPS {
        return Err(SpsError("too many short term RPS"));
    }
    let mut delta_pocs: Vec<u32> = Vec::with_capacity(usize::try_from(sets).unwrap_or(0));
    for index in 0..sets {
        let count = skip_short_term_rps(&mut bits, index, &delta_pocs)?;
        delta_pocs.push(count);
    }

    if bits.bit()? == 1 {
        // `ps.c:1419`: `sps->num_long_term_ref_pics_sps = get_ue_golomb_long(gb)` is stored in `uint8_t` (`hevc/ps.h:269`)
        // before the `> HEVC_MAX_LONG_TERM_REF_PICS` check.
        let count = bits.ue_long()? & 0xFF;
        if count > MAX_LONG_TERM_REF_PICS {
            return Err(SpsError("too many long term ref pics"));
        }
        let poc_bits = usize::try_from(log2_max_poc_lsb).unwrap_or(0);
        for _ in 0..count {
            bits.skip(poc_bits)?; // lt_ref_pic_poc_lsb_sps
            bits.skip(1)?; // used_by_curr_pic_lt_sps_flag
        }
    }
    bits.skip(2)?; // sps_temporal_mvp_enabled_flag, strong_intra_smoothing_enabled_flag
    let vui = if bits.bit()? == 1 {
        Some(parse_vui(&mut bits, chroma_format_idc, width, height, max_sub_layers)?)
    } else {
        None
    };

    // `ps.c:1439-1527`: `sps_extension_flag` (range, multilayer, 3D, SCC extensions) must be consumed so the
    // end-of-SPS `get_bits_left(gb) < 0` check (`ps.c:1674`) sees the exact final bit position.
    if bits.bit()? == 1 {
        let range_ext = bits.bit()? == 1;
        let multilayer_ext = bits.bit()? == 1;
        let ext_3d = bits.bit()? == 1;
        let scc_ext = bits.bit()? == 1;
        bits.skip(4 + if range_ext { 9 } else { 0 } + usize::from(multilayer_ext))?;
        if ext_3d {
            bits.skip(2)?;
            bits.ue_long()?;
            bits.skip(7)?;
            bits.ue_long()?;
            bits.skip(5)?;
        }
        if scc_ext {
            bits.skip(1)?;
            if bits.bit()? == 1 {
                let _ = bits.ue_short();
                let _ = bits.ue_short();
                if bits.bit()? == 1 {
                    let num_init = bits.ue_short()?.checked_add(1).ok_or(SpsError("palette overflow"))?;
                    if num_init > MAX_PALETTE_PREDICTOR_SIZE {
                        return Err(SpsError("sps_num_palette_predictor_initializers out of range"));
                    }
                    let comps = if chroma_format_idc == 0 { 1 } else { 3 };
                    for comp in 0..comps {
                        let bd = usize::try_from(if comp == 0 { bit_depth } else { bit_depth_chroma }).unwrap_or(0);
                        for _ in 0..num_init {
                            bits.skip(bd)?;
                        }
                    }
                }
            }
            bits.skip(3)?;
        }
    }

    // `ps.c:1615-1660`: CTB size (`4..=6`), coded width/height alignment to `min_cb_size` (`av_zero_extend` ->
    // `"Invalid coded frame dimensions."`), and transform hierarchy/block size checks.
    let log2_ctb_size = log2_min_cb + diff_cb;
    if !(4..=MAX_LOG2_CTB_SIZE).contains(&log2_ctb_size) {
        return Err(SpsError("CTB size out of range"));
    }
    let cb_mask = (1u32 << log2_min_cb) - 1;
    if (width & cb_mask) != 0 || (height & cb_mask) != 0 {
        return Err(SpsError("invalid coded frame dimensions"));
    }
    let max_trafo_depth = log2_ctb_size - log2_min_tb;
    if max_trafo_depth_inter > max_trafo_depth
        || max_trafo_depth_intra > max_trafo_depth
        || diff_tb.saturating_add(log2_min_tb) > log2_ctb_size.min(5)
    {
        return Err(SpsError("transform hierarchy or block size out of range"));
    }

    // `ps.c:1674`: `if (get_bits_left(gb) < 0) { av_log(..., "Overread SPS by %d bits\n", ...); return AVERROR_INVALIDDATA; }`
    if bits.left() < 0 {
        return Err(SpsError("SPS read past its end"));
    }

    Ok((
        sps_id,
        Sps {
            chroma_format_idc,
            width,
            height,
            display_size,
            profile,
            level,
            bit_depth,
            num_reorder_pics,
            vui,
        },
    ))
}

/// One `st_ref_pic_set(index)` of the SPS (`ff_hevc_decode_short_term_rps`, `libavcodec/hevc/ps.c:112-258`): returns
/// its `NumDeltaPocs` (the later sets predict from it).
fn skip_short_term_rps(bits: &mut Bits<'_>, index: u32, earlier: &[u32]) -> Result<u32, SpsError> {
    if index != 0 && bits.bit()? == 1 {
        // inter_ref_pic_set_prediction_flag: predicted from the previous set
        bits.skip(1)?; // delta_rps_sign
        // `ps.c:125`: `abs_delta_rps = get_ue_golomb_long(gb) + 1` is stored in `uint16_t` before checking `1..=32768`.
        let abs_delta_rps = bits.ue_long()?.wrapping_add(1) & 0xFFFF;
        if !(1..=32_768).contains(&abs_delta_rps) {
            return Err(SpsError("abs_delta_rps out of range"));
        }
        let prev = usize::try_from(index - 1).unwrap_or(earlier.len());
        let reference = *earlier.get(prev).ok_or(SpsError("RPS reference"))?;
        let mut k = 0u32;
        for _ in 0..=reference {
            let used = bits.bit()? == 1;
            if used || bits.bit()? == 1 {
                k += 1;
            }
        }
        if k >= 32 {
            return Err(SpsError("invalid num_delta_pocs"));
        }
        return Ok(k);
    }
    // `ps.c:158`: `rps->num_negative_pics = get_ue_golomb_long(gb)` is stored in `uint8_t` (`hevc/ps.h:70`) before
    // checking `>= HEVC_MAX_REFS`.
    let negative = bits.ue_long()? & 0xFF;
    let positive = bits.ue_long()?;
    if negative >= MAX_REFS || positive >= MAX_REFS {
        return Err(SpsError("too many refs in a short term RPS"));
    }
    for _ in 0..negative + positive {
        // `ps.c:167-170`: `delta_poc = get_ue_golomb_long(gb) + 1` must be in `1..=32768`.
        let delta_poc = bits.ue_long()?.wrapping_add(1);
        if !(1..=32_768).contains(&delta_poc) {
            return Err(SpsError("delta_poc out of range"));
        }
        bits.skip(1)?; // used_by_curr_pic_flag
    }
    Ok(negative + positive)
}

/// `decode_vui` (`libavcodec/hevc/ps.c:942-1062`): decodes the VUI and consumes the remaining VUI fields (including
/// FFmpeg's `show_bits(21) == 0x100000` default display window check and its alternative-syntax retry on overread) so
/// the bit reader finishes at the exact end of the VUI.
fn parse_vui(
    bits: &mut Bits<'_>,
    chroma_format_idc: u32,
    width: u32,
    height: u32,
    max_sub_layers: u32,
) -> Result<HevcVui, SpsError> {
    let mut common = common_vui(bits)?;
    bits.skip(1)?; // neutral_chroma_indication_flag
    let field_seq = bits.bit()? == 1;
    let frame_field_info_present = bits.bit()? == 1;

    let backup_at = bits.at;
    // `ps.c:979-984`: skip `default_display_window_flag` if `get_bits_left(gb) >= 68 && show_bits(gb, 21) == 0x100000`.
    let skip_def_disp = bits.left() >= 68 && {
        let save = bits.at;
        let p21 = bits.bits(21).unwrap_or(0);
        bits.at = save;
        p21 == 0x100000
    };
    if !skip_def_disp && bits.bit()? == 1 {
        let _ = check_window(bits, chroma_format_idc, width, height);
    }

    let mut min_spatial_segmentation_idc = None;
    for alt in [false, true] {
        common.timing = None;
        min_spatial_segmentation_idc = None;
        if bits.bit()? == 1 {
            if bits.left() < 66 && !alt {
                bits.at = backup_at;
                continue;
            }
            let (units, scale) = (bits.bits(32)?, bits.bits(32)?);
            if units != 0 && scale != 0 {
                common.timing = Some((units, scale));
            }
            if bits.bit()? == 1 {
                bits.ue_long()?;
            }
            if bits.bit()? == 1 {
                let _ = skip_hrd(bits, true, max_sub_layers);
            }
        }
        if bits.bit()? == 1 {
            if bits.left() < 8 && !alt {
                bits.at = backup_at;
                continue;
            }
            bits.skip(3)?;
            min_spatial_segmentation_idc = Some(bits.ue_long()?);
            for _ in 0..4 {
                bits.ue_long()?;
            }
        }
        if bits.left() < 1 && !alt {
            bits.at = backup_at;
            continue;
        }
        break;
    }

    Ok(HevcVui {
        common,
        field_seq,
        frame_field_info_present,
        min_spatial_segmentation_idc,
    })
}
