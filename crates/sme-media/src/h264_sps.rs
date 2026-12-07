// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Michael Niedermayer <michaelni@gmx.at>
// Copyright (C) 2012 - 2013 Guillaume Martres
// Copyright (C) 2012 - 2013 Mickael Raulet
// Copyright (C) 2012 - 2013 Gildas Cocherel
// Copyright (C) 2013 Vittorio Giovara
// Copyright (c) 2004 Alex Beregszaszi
// Copyright (c) 2004 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: ported to Rust (the fields of the SPS up to the VUI's picture structure flag,
// with a bounded bit reader and no allocation per bit), 2026-10-23; FFmpeg's reader past the end, its three
// extradata attempts and its three Exp-Golomb readers, 2026-10-25; RBSP start-code stop, `get_ue_golomb_long` in HRD,
// `num_reorder_frames` refusal and MP4 escape retry, 2026-10-27; FFmpeg's NAL split of the extradata, its PPS
// reader as far as it refuses, `get_ue_golomb`, `get_se_golomb` and `get_se_golomb_long`, the picture size check and the
// SAR denominator, 2026-11-14.
// Derived from: ffmpeg/libavcodec/h264_ps.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h2645_vui.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h2645data.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h264_parse.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h2645_parse.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h2645_parse.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/golomb.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/golomb.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/get_bits.h @ 1041abdc962f
// Derived from: ffmpeg/libavutil/imgutils.c @ 1041abdc962f

//! The H.264 sequence parameter set up to the video usability information: what ffprobe prints as
//! `sample_aspect_ratio`, `display_aspect_ratio`, `field_order` and the four colour fields comes from here when the
//! container does not state it. Only the fields up to and including `pic_struct_present_flag` are read, and every bad
//! or cut SPS is an [`SpsError`], never a panic. Nothing here recurses; every loop is bounded by a count FFmpeg also
//! limits, by the 16-bit size of an `avcC` entry, or by [`MAX_PARAMETER_SET_NALS`].
//!
//! [`sps_of_avcc`] reads a record the way `ff_h264_decode_extradata` does: every SPS and PPS entry, split
//! into NAL units as `ff_h2645_packet_split` splits it, the SPS in three attempts, the PPS as far as it can be refused.
//! The SPS it gives is the one the record's PPS list refers to, because that is the SPS a stream's slices reach and
//! ffprobe prints; a record FFmpeg fails on, or one without a readable PPS, gives none (measured with the reference's
//! ffprobe).

use std::borrow::Cow;

pub use crate::nal_split::MAX_SPS_BYTES;
use crate::nal_split::{extract_nal, nal_size_bits};

/// Why an SPS was not read. FFmpeg refuses the same SPS, so the decoder it drives would not use it either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpsError(pub &'static str);

/// The values of the VUI that ffprobe's fields depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vui {
    /// The sample aspect ratio the VUI gives (numerator, denominator); `(0, 1)` when it gives none.
    pub sar: (u32, u32),
    /// `video_signal_type_present_flag`.
    pub video_signal_type_present: bool,
    /// `video_full_range_flag` when the signal type is present.
    pub full_range: bool,
    /// Colour primaries, transfer characteristics and matrix coefficients when `colour_description_present_flag` is set,
    /// with the values FFmpeg treats as invalid turned into "unspecified" (2).
    pub colour: Option<(u8, u8, u8)>,
    /// `pic_struct_present_flag`; false also when the VUI is cut short the way FFmpeg tolerates.
    pub pic_struct_present: bool,
    /// The chroma sample location as `AVChromaLocation` (1 left … 6 bottom; 0 unspecified): `left` (1) when the VUI gives
    /// none (`ff_h2645_decode_common_vui_params`).
    pub chroma_location: u8,
    /// `max_num_reorder_frames` of the bitstream restriction, when the VUI has one that is readable and at most 16.
    pub num_reorder_frames: Option<u32>,
    /// `bitstream_restriction_flag` as FFmpeg keeps it: set and readable to its end (a restriction read past the end is
    /// forgotten, `decode_vui_parameters`). Without it the decoder derives the depth.
    pub bitstream_restriction: bool,
    /// H.264 VUI timing as `(num_units_in_tick, time_scale)`.
    pub timing: Option<(u32, u32)>,
}

/// What of an SPS ffprobe's fields need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sps {
    /// `frame_mbs_only_flag`: every picture is a frame.
    pub frame_mbs_only: bool,
    /// The VUI, when the SPS has one.
    pub vui: Option<Vui>,
    /// `level_idc`.
    pub level_idc: u32,
    /// `max_num_ref_frames` (FFmpeg's `ref_frame_count`), at most 16.
    pub ref_frame_count: u32,
    /// The picture's width in macroblocks.
    pub mb_width: u32,
    /// The picture's height in macroblocks (frame macroblocks: twice the map units of a field-coded stream).
    pub mb_height: u32,
    /// Visible width and height after SPS cropping.
    pub display_size: (u32, u32),
}

/// `level_max_dpb_mbs` (`h264_ps.c`): the decoded picture buffer size in macroblocks per `level_idc`.
const LEVEL_MAX_DPB_MBS: [(u32, u32); 16] = [
    (10, 396),
    (11, 900),
    (12, 2376),
    (13, 2376),
    (20, 2376),
    (21, 4752),
    (22, 8100),
    (30, 8100),
    (31, 18000),
    (32, 20480),
    (40, 32768),
    (41, 32768),
    (42, 34816),
    (50, 110400),
    (51, 184320),
    (52, 184320),
];

/// `H264_MAX_DPB_FRAMES`.
const MAX_DPB_FRAMES: u32 = 16;

impl Sps {
    /// The `num_reorder_frames` FFmpeg's decoder derives for an SPS without a bitstream restriction (`h264_ps.c`, after
    /// the VUI): 15, or fewer when the level's buffer holds fewer pictures of this size; `None` when it derives nothing
    /// (the SPS states the depth, or `max_num_ref_frames` is 0 and the depth stays 0).
    pub fn derived_num_reorder_frames(&self) -> Option<u32> {
        if self.vui.is_some_and(|vui| vui.bitstream_restriction) || self.ref_frame_count == 0 {
            return None;
        }
        let most = MAX_DPB_FRAMES - 1;
        let picture = self.mb_width.saturating_mul(self.mb_height).max(1);
        Some(
            LEVEL_MAX_DPB_MBS
                .iter()
                .find(|&&(level, _)| level == self.level_idc)
                .map_or(most, |&(_, mbs)| (mbs / picture).min(most)),
        )
    }
}

/// `ff_h2645_pixel_aspect`: the sample aspect ratios of `aspect_ratio_idc` 0 to 16.
const PIXEL_ASPECT: [(u32, u32); 17] = [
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
    (4, 3),
    (3, 2),
    (2, 1),
];

/// `EXTENDED_SAR`: the `aspect_ratio_idc` that is followed by an explicit ratio.
const EXTENDED_SAR: u32 = 255;

/// The most coded picture buffers an HRD may describe (`cpb_count > 32` is invalid).
const MAX_CPB_COUNT: u32 = 32;

/// A reader of bits from an RBSP (the NAL unit without its header and emulation prevention bytes).
///
/// [`Bits::new`] refuses every read past the end. [`Bits::ffmpeg`] reads as FFmpeg's checked `GetBitContext` does
/// (`get_bits.h`): a read past `end` is not an error, the bits come from `data` (zeros past it, the padding) and the
/// position stops 8 bits past `end` (`size_in_bits_plus8`); [`Bits::left`] is then negative, which the caller judges.
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    pub(crate) at: usize,
    /// The bits that count: [`Bits::left`] is measured to here.
    end: usize,
    /// Reads past `end` go on as FFmpeg's do.
    overread: bool,
}

impl<'a> Bits<'a> {
    /// A strict reader over all of `data`.
    #[cfg(test)]
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            at: 0,
            end: data.len().saturating_mul(8),
            overread: false,
        }
    }

    /// FFmpeg's reader over the first `end` bits of `data` (`init_get_bits` with `end` bits).
    pub(crate) fn ffmpeg(data: &'a [u8], end: usize) -> Self {
        Self {
            data,
            at: 0,
            end,
            overread: true,
        }
    }

    /// `get_bits_left`: negative after a read past the end.
    pub(crate) fn left(&self) -> i64 {
        i64::try_from(self.end).unwrap_or(i64::MAX) - i64::try_from(self.at).unwrap_or(i64::MAX)
    }

    /// The bit at `position`; 0 past the data.
    fn raw(&self, position: usize) -> u32 {
        self.data
            .get(position / 8)
            .map_or(0, |byte| u32::from((byte >> (7 - position % 8)) & 1))
    }

    fn take(&mut self, count: usize) -> Result<(), SpsError> {
        if self.overread {
            self.at = self.at.saturating_add(count).min(self.end.saturating_add(8));
        } else if self.left() < i64::try_from(count).unwrap_or(i64::MAX) {
            return Err(SpsError("SPS cut short"));
        } else {
            self.at += count;
        }
        Ok(())
    }

    pub(crate) fn bit(&mut self) -> Result<u32, SpsError> {
        self.bits(1)
    }

    /// The next bit without taking it; 0 past the end.
    pub(crate) fn peek_bit(&self) -> u32 {
        self.raw(self.at)
    }

    pub(crate) fn bits(&mut self, count: usize) -> Result<u32, SpsError> {
        if count > 32 {
            return Err(SpsError("SPS cut short"));
        }
        let mut value = 0u64;
        for i in 0..count {
            value = (value << 1) | u64::from(self.raw(self.at.saturating_add(i)));
        }
        self.take(count)?;
        Ok(value as u32)
    }

    pub(crate) fn skip(&mut self, count: usize) -> Result<(), SpsError> {
        self.take(count)
    }

    /// An unsigned Exp-Golomb code of at most 32 bits.
    pub(crate) fn ue(&mut self) -> Result<u32, SpsError> {
        let zeros = (0..32)
            .take_while(|&i| self.raw(self.at.saturating_add(i)) == 0)
            .count();
        if zeros > 31 {
            return Err(SpsError("Exp-Golomb code too long"));
        }
        self.take(zeros)?;
        let code = u64::from(self.bits(zeros + 1)?);
        code.checked_sub(1)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or(SpsError("Exp-Golomb code too large"))
    }

    /// `get_ue_golomb_long` (`libavcodec/golomb.h:104-113`): peeks 32 bits, skips `log = 31 - av_log2(buf)` bits
    /// (at most 31 when all 32 peeked bits are zero), reads `log + 1` bits, and subtracts 1 with wrapping arithmetic.
    pub(crate) fn ue_long(&mut self) -> Result<u32, SpsError> {
        let zeros = (0..31)
            .take_while(|&i| self.raw(self.at.saturating_add(i)) == 0)
            .count();
        self.take(zeros)?;
        Ok(self.bits(zeros + 1)?.wrapping_sub(1))
    }

    /// `get_ue_golomb_31`: a 9-bit look-up (`ff_golomb_vlc_len`, `ff_ue_golomb_vlc_code` in `golomb.c`). A code with
    /// more than 4 leading zeros does not fit the window: it takes `2 * zeros + 1` bits and gives 32 (31 for exactly
    /// `000001000`), as the tables do. The values follow the tables' rule, so they are computed, not copied.
    pub(crate) fn ue31(&mut self) -> Result<u32, SpsError> {
        let window = (0..9).fold(0u32, |acc, i| (acc << 1) | self.raw(self.at.saturating_add(i)));
        let zeros = 9 - (32 - window.leading_zeros()) as usize;
        self.take(2 * zeros + 1)?;
        Ok(match zeros {
            0..=4 => (window >> (8 - 2 * zeros)) - 1,
            _ if window == 8 => 31,
            _ => 32,
        })
    }

    /// `get_ue_golomb`: as [`Bits::ue`] up to 12 leading zeros; a longer code is taken and refused (`log < 7`).
    pub(crate) fn ue_short(&mut self) -> Result<u32, SpsError> {
        let zeros = (0..32)
            .take_while(|&i| self.raw(self.at.saturating_add(i)) == 0)
            .count();
        if zeros > 12 {
            self.take((2 * zeros + 1).min(32))?;
            return Err(SpsError("invalid Exp-Golomb code"));
        }
        self.ue()
    }

    /// A signed Exp-Golomb code.
    pub(crate) fn se(&mut self) -> Result<i64, SpsError> {
        let code = i64::from(self.ue()?);
        Ok(if code & 1 == 1 { (code + 1) / 2 } else { -(code / 2) })
    }

    /// `LAST_SKIP_BITS` of FFmpeg's checked reader: forward, at most to 8 bits past the end.
    fn advance(&mut self, count: usize) {
        self.at = self.at.saturating_add(count).min(self.end.saturating_add(8));
    }

    /// `UPDATE_CACHE` then `GET_CACHE` (`get_bits.h`): the four bytes at the position's byte, shifted left by the bits
    /// of that byte already taken. Its low bits are zero, so only 25 to 32 bits of it are the stream's.
    fn cache(&self) -> u32 {
        let byte = self.at / 8;
        let word = (0..4).fold(0u32, |word, i| {
            (word << 8) | u32::from(self.data.get(byte.saturating_add(i)).copied().unwrap_or(0))
        });
        word << (self.at % 8)
    }

    /// The code of up to four leading zeros in the top nine bits of `cache`: `(zeros, code)`, the code being the
    /// value plus one, as `ff_golomb_vlc_len` and the `ff_*_golomb_vlc_code` tables hold it (`golomb.c`).
    fn short_code(cache: u32) -> (usize, u32) {
        let window = cache >> 23;
        let zeros = 9usize.saturating_sub((32 - window.leading_zeros()) as usize);
        (zeros, window >> (8usize.saturating_sub(2 * zeros)))
    }

    /// `get_ue_golomb` (`golomb.h:53-87`): `None` is its `AVERROR_INVALIDDATA` (more than 12 leading zeros in the
    /// cache), after it has taken the bits FFmpeg takes: `2 * zeros + 1`, or 63 when the cache is all zeros.
    pub(crate) fn ue_golomb(&mut self) -> Option<u32> {
        let cache = self.cache();
        if cache >= 1 << 27 {
            let (zeros, code) = Self::short_code(cache);
            self.advance(2 * zeros + 1);
            return code.checked_sub(1);
        }
        // `log = 2 * av_log2(buf) - 31` with `av_log2(0) == 0`.
        let top = 31 - (cache | 1).leading_zeros() as usize;
        self.advance(63 - 2 * top);
        let log = (2 * top).checked_sub(31).filter(|&log| log >= 7)?;
        (cache >> log).checked_sub(1)
    }

    /// `get_se_golomb` (`golomb.h`, the reader without a 64-bit cache): the table for up to four leading zeros, else
    /// the zeros are skipped, the cache is filled again and `32 - log` bits of it are the code. A code longer than
    /// the cache gives what FFmpeg's arithmetic gives, never an error.
    pub(crate) fn se_golomb(&mut self) -> i32 {
        let cache = self.cache();
        let code = if cache >= 1 << 27 {
            let (zeros, code) = Self::short_code(cache);
            self.advance(2 * zeros + 1);
            code
        } else {
            let log = 31 - (cache | 1).leading_zeros() as usize;
            self.advance(31 - log);
            let code = self.cache() >> log;
            self.advance(32 - log);
            code
        };
        // `sign = -(buf & 1); buf = ((buf >> 1) ^ sign) - sign`, in 32-bit arithmetic.
        let sign = (code & 1).wrapping_neg();
        twos_complement(((code >> 1) ^ sign).wrapping_sub(sign))
    }

    /// `get_se_golomb_long` (`golomb.h`): [`Bits::ue_long`] mapped to a signed value in 32-bit arithmetic; it takes any
    /// code.
    pub(crate) fn se_long(&mut self) -> Result<i32, SpsError> {
        let code = self.ue_long()?;
        let sign = (code & 1).wrapping_sub(1);
        Ok(twos_complement(((code >> 1) ^ sign).wrapping_add(1)))
    }
}

/// The `int` FFmpeg's 32-bit unsigned arithmetic ends in: the same bits, read as two's complement.
fn twos_complement(value: u32) -> i32 {
    i32::from_ne_bytes(value.to_ne_bytes())
}

/// Reads a scaling list (`decode_scaling_list`, `h264_ps.c:200-227`): only the bits matter here, not the factors.
fn skip_scaling_list(bits: &mut Bits<'_>, size: usize) -> Result<(), SpsError> {
    if bits.bit()? == 0 {
        return Ok(());
    }
    let (mut last, mut next) = (8i32, 8i32);
    for i in 0..size {
        if next != 0 {
            let delta = bits.se_golomb();
            if !(-128..=127).contains(&delta) {
                return Err(SpsError("invalid delta scale"));
            }
            next = (last + delta) & 0xff;
        }
        if i == 0 && next == 0 {
            break;
        }
        if next != 0 {
            last = next;
        }
    }
    Ok(())
}

/// The lists of a scaling matrix that is present (`decode_scaling_matrices`, `h264_ps.c:229-266`): six 4x4 lists, then
/// the 8x8 lists when `eight_by_eight` (always in an SPS; in a PPS with `transform_8x8_mode`): two, or six for 4:4:4.
fn skip_scaling_matrices(bits: &mut Bits<'_>, eight_by_eight: bool, chroma_format_idc: u32) -> Result<(), SpsError> {
    for _ in 0..6 {
        skip_scaling_list(bits, 16)?;
    }
    if eight_by_eight {
        for _ in 0..if chroma_format_idc == 3 { 6 } else { 2 } {
            skip_scaling_list(bits, 64)?;
        }
    }
    Ok(())
}

/// An SPS as FFmpeg's parameter set list holds it: what ffprobe prints, and what the PPS reader needs of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StoredSps {
    sps: Sps,
    /// `seq_parameter_set_id`, below [`MAX_SPS_COUNT`].
    id: u32,
    profile_idc: u32,
    /// One of `constraint_set0_flag` to `constraint_set2_flag` is set (`constraint_set_flags & 7`).
    constraint_set_012: bool,
    bit_depth_luma: u32,
    chroma_format_idc: u32,
}

/// `MAX_SPS_COUNT` (`h264_ps.h`).
const MAX_SPS_COUNT: u32 = 32;

/// `MAX_PPS_COUNT` (`h264_ps.h`).
const MAX_PPS_COUNT: u32 = 256;

/// The most NAL units read from one record. An `avcC` holds at most 31 SPS and 255 PPS entries; an entry holds one NAL
/// unless start codes cut it into more (`ff_h2645_packet_split`). FFmpeg has no such limit; a record with more is
/// refused here so that a hostile record cannot make the reader parse thousands of parameter sets.
const MAX_PARAMETER_SET_NALS: usize = 512;

/// The parameter sets FFmpeg holds after it has read an extradata (`H264ParamSets`).
#[derive(Debug, Default)]
struct ParamSets {
    /// `sps_list`, by `seq_parameter_set_id`.
    sps: [Option<StoredSps>; 32],
    /// `pps_list`: `pic_parameter_set_id` and the SPS the PPS took when it was read (`pps->sps`).
    pps: Vec<(u32, StoredSps)>,
    /// NAL units read so far, against [`MAX_PARAMETER_SET_NALS`].
    nals: usize,
}

/// Parses an SPS NAL unit (with its one-byte NAL header, as `avcC` holds it), as FFmpeg reads an `avcC` entry that holds
/// it and nothing after it (`decode_extradata_ps`, `h264_parse.c:367-417`).
///
/// # Errors
///
/// [`SpsError`] for an SPS FFmpeg's decoder refuses (a field outside its limits, or the bits end early).
pub fn parse_sps_nal(nal: &[u8]) -> Result<Sps, SpsError> {
    let &header = nal.first().ok_or(SpsError("empty SPS"))?;
    if header & 0x80 != 0 || (header & 0x1F) != 7 {
        return Err(SpsError("not an SPS NAL unit"));
    }
    let length = u16::try_from(nal.len()).map_err(|_| SpsError("SPS longer than an avcC entry"))?;
    let mut entry = Vec::with_capacity(nal.len() + 2);
    entry.extend_from_slice(&length.to_be_bytes());
    entry.extend_from_slice(nal);
    let mut sets = ParamSets::default();
    decode_extradata_ps(&entry, entry.len(), true, &mut sets)?;
    let mut kept = sets.sps.iter().flatten();
    match (kept.next(), kept.next()) {
        (Some(only), None) => Ok(only.sps),
        _ => Err(SpsError("the NAL does not give one SPS")),
    }
}

/// One NAL unit as `ff_h2645_packet_split` leaves it (`H2645NAL`).
struct Nal<'a> {
    /// `nal->data` from the NAL's first byte. Borrowed, it is the source buffer with everything that follows the NAL
    /// (no escape was found, so FFmpeg copies nothing and its reader sees those bytes past the end); owned, it is the
    /// copy without the emulation prevention bytes, which FFmpeg pads with zeros.
    data: Cow<'a, [u8]>,
    /// `nal->size_bits` (`get_bit_length`): the bits of `data` that count, the NAL header included.
    size_bits: usize,
    /// `nal->raw_data`: the source buffer from the NAL's first byte to its end.
    raw: &'a [u8],
    /// `nal->raw_size`: the bytes of `raw` the NAL takes.
    raw_size: usize,
}

/// The three attempts of `decode_extradata_ps` on an SPS NAL (`h264_parse.c:383-398`): the NAL without its trailing
/// bits, then the raw NAL (`nal->raw_data + 1, nal->raw_size - 1`), then the first again with a read past the end
/// ignored ("Overread VUI"). A refusal for anything but the end is the same in every attempt.
fn decode_sps_nal(nal: &Nal<'_>) -> Result<StoredSps, SpsError> {
    let data = nal.data.get(1..).unwrap_or_default();
    let end = nal.size_bits.saturating_sub(8);
    if let Ok(sps) = read_sps(&mut Bits::ffmpeg(data, end), false) {
        return Ok(sps);
    }
    let raw = nal.raw.get(1..).unwrap_or_default();
    let raw_bits = nal.raw_size.saturating_sub(1).saturating_mul(8);
    if let Ok(sps) = read_sps(&mut Bits::ffmpeg(raw, raw_bits), false) {
        return Ok(sps);
    }
    read_sps(&mut Bits::ffmpeg(data, end), true)
}

/// `decode_extradata_ps` (`h264_parse.c:367-417`) over the first `size` bytes of `buffer`, which goes on to the end of
/// the extradata: `ff_h2645_packet_split` (`h2645_parse.c:527-647`) with two-byte NAL sizes when `nalff`, else by
/// start codes, and each SPS and PPS NAL read into `sets` as it is found.
///
/// A split that fails (a NAL size of 0 or past the end, no start code) ends the call without an error, as FFmpeg's
/// does; it can only fail before the first NAL, so reading the NALs while splitting gives what FFmpeg gets by
/// splitting first.
///
/// # Errors
///
/// [`SpsError`] when an SPS fails all three attempts or a PPS is refused; the NALs after it are not read.
fn decode_extradata_ps(buffer: &[u8], size: usize, nalff: bool, sets: &mut ParamSets) -> Result<(), SpsError> {
    let length = size.min(buffer.len());
    let at = |i: usize| buffer.get(i).copied().unwrap_or(0);
    let mut pos = 0usize;
    let mut next_avc = if nalff { 0 } else { length };
    while length.saturating_sub(pos) >= 4 {
        let extract_length;
        if pos == next_avc {
            // `get_nalsize` (`h2645_parse.h`) with a two-byte size.
            let nal_size = usize::from(u16::from_be_bytes([at(pos), at(pos + 1)]));
            pos += 2;
            if nal_size == 0 || nal_size > length - pos {
                return Ok(());
            }
            next_avc = pos + nal_size;
            extract_length = nal_size;
        } else {
            // `find_next_start_code`: to the byte after the next `00 00 01`, or to the end of this NAL's bytes.
            let step = if pos + 3 >= next_avc {
                next_avc.saturating_sub(pos)
            } else {
                let mut i = 0;
                while pos + i + 3 < next_avc && !(at(pos + i) == 0 && at(pos + i + 1) == 0 && at(pos + i + 2) == 1) {
                    i += 1;
                }
                i + 3
            };
            pos = (pos + step).min(length);
            if pos == length {
                return Ok(());
            }
            if pos >= next_avc {
                pos = next_avc;
                continue;
            }
            extract_length = (length - pos).min(next_avc - pos);
        }
        let raw = buffer.get(pos..).unwrap_or_default();
        let (data, nal_bytes, raw_size) = extract_nal(raw, extract_length);
        pos += raw_size;
        // "see commit 3566042a0": trailing zeros stay before a PES start code.
        let skip_trailing_zeros =
            !(length - pos >= 4 && buffer.get(pos..pos + 4) == Some([0u8, 0, 1, 0xE0].as_slice()));
        let size_bits = nal_size_bits(&data, nal_bytes, 1, skip_trailing_zeros);
        if nal_bytes == 0 || size_bits == 0 {
            continue;
        }
        // `h264_parse_nal_header`: a NAL with the forbidden bit set is skipped.
        let header = data.first().copied().unwrap_or(0);
        if header & 0x80 != 0 {
            continue;
        }
        sets.nals += 1;
        if sets.nals > MAX_PARAMETER_SET_NALS {
            return Err(SpsError("too many NAL units in the parameter sets"));
        }
        let nal = Nal {
            data,
            size_bits,
            raw,
            raw_size,
        };
        match header & 0x1F {
            7 => {
                let sps = decode_sps_nal(&nal)?;
                if let Some(slot) = usize::try_from(sps.id).ok().and_then(|id| sets.sps.get_mut(id)) {
                    *slot = Some(sps);
                }
            }
            8 => {
                let mut bits = Bits::ffmpeg(nal.data.get(1..).unwrap_or_default(), nal.size_bits.saturating_sub(8));
                let (id, sps) = read_pps(&mut bits, sets)?;
                sets.pps.retain(|&(held, _)| held != id);
                sets.pps.push((id, sps));
            }
            _ => {}
        }
    }
    Ok(())
}

/// `ff_h264_decode_seq_parameter_set` up to the VUI; a read past the end is a refusal unless `ignore_truncation`.
fn read_sps(bits: &mut Bits<'_>, ignore_truncation: bool) -> Result<StoredSps, SpsError> {
    let profile_idc = bits.bits(8)?;
    let constraint_set_012 = bits.bits(8)? & 0xE0 != 0; // the constraint flags and reserved bits
    let level_idc = bits.bits(8)?;
    let sps_id = bits.ue31()?;
    if sps_id >= MAX_SPS_COUNT {
        return Err(SpsError("sps_id out of range"));
    }
    // `chroma_format_idc` is 1 (4:2:0) and the samples have 8 bits for the profiles that do not state them.
    let mut chroma_format = 1u32;
    let mut bit_depth_luma = 8u32;
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 144
    ) {
        let chroma_format_idc = bits.ue31()?;
        chroma_format = chroma_format_idc;
        if chroma_format_idc > 3 {
            return Err(SpsError("chroma_format_idc out of range"));
        }
        if chroma_format_idc == 3 && bits.bit()? == 1 {
            return Err(SpsError("residual colour transform"));
        }
        let luma = bits.ue31()? + 8;
        let chroma = bits.ue31()? + 8;
        if chroma != luma || !(8..=14).contains(&luma) {
            return Err(SpsError("unsupported bit depth"));
        }
        bit_depth_luma = luma;
        bits.skip(1)?; // qpprime_y_zero_transform_bypass_flag
        if bits.bit()? == 1 {
            // seq_scaling_matrix_present_flag
            skip_scaling_matrices(bits, true, chroma_format_idc)?;
        }
    }
    let log2_max_frame_num_minus4 = bits.ue31()?;
    if log2_max_frame_num_minus4 > 12 {
        return Err(SpsError("log2_max_frame_num_minus4 out of range"));
    }
    match bits.ue31()? {
        0 => {
            if bits.ue31()? > 12 {
                return Err(SpsError("log2_max_poc_lsb out of range"));
            }
        }
        1 => {
            // `h264_ps.c:399-424`: the three offsets are `get_se_golomb_long`, which takes any code; only `INT32_MIN`
            // is refused.
            bits.skip(1)?;
            if bits.se_long()? == i32::MIN || bits.se_long()? == i32::MIN {
                return Err(SpsError(
                    "offset_for_non_ref_pic or offset_for_top_to_bottom_field out of range",
                ));
            }
            let cycle = bits.ue_golomb().filter(|&cycle| cycle < 256);
            for _ in 0..cycle.ok_or(SpsError("poc_cycle_length overflow"))? {
                if bits.se_long()? == i32::MIN {
                    return Err(SpsError("offset_for_ref_frame out of range"));
                }
            }
        }
        2 => {}
        _ => return Err(SpsError("poc_type out of range")),
    }
    let ref_frame_count = bits.ue31()?;
    if ref_frame_count > 16 {
        return Err(SpsError("too many reference frames"));
    }
    bits.skip(1)?; // gaps_in_frame_num_allowed_flag
    // An invalid code is `AVERROR_INVALIDDATA + 1` in FFmpeg, which its size check below refuses.
    let (width, height) = (bits.ue_golomb(), bits.ue_golomb());
    let frame_mbs_only = bits.bit()? == 1;
    if !frame_mbs_only {
        bits.skip(1)?; // mb_adaptive_frame_field_flag
    }
    let (Some(width), Some(height)) = (width, height) else {
        return Err(SpsError("mb_width/height overflow"));
    };
    let width_mbs = u64::from(width) + 1;
    let height_map_units = u64::from(height) + 1;
    let height_mbs = height_map_units * (2 - u64::from(frame_mbs_only));
    // `h264_ps.c:463-469`: `av_image_check_size(16 * mb_width, 16 * mb_height)`, which without a pixel format takes a
    // line of `8 * width + 1024` bytes and refuses a picture whose lines times `height + 128` reach `INT_MAX`
    // (`av_image_check_size2`, `imgutils.c`). `get_ue_golomb` values are below 2^13, so nothing here overflows.
    let limit = u64::from(i32::MAX.unsigned_abs());
    if (8 * 16 * width_mbs + 1024) * (16 * height_mbs + 128) >= limit {
        return Err(SpsError("mb_width/height overflow"));
    }
    bits.skip(1)?; // direct_8x8_inference_flag
    let mut display_size = (width_mbs * 16, height_mbs * 16);
    if bits.bit()? == 1 {
        // The crop offsets (left, right, top, bottom) must leave a picture: `h264_ps.c` refuses the SPS otherwise (the
        // reference's ffprobe then drops the stream's profile and everything else the SPS gave; measured).
        // An invalid code is a huge unsigned value there, which the same check refuses.
        let crop = (bits.ue_golomb(), bits.ue_golomb(), bits.ue_golomb(), bits.ue_golomb());
        let (Some(left), Some(right), Some(top), Some(bottom)) = crop else {
            return Err(SpsError("crop values invalid"));
        };
        let (horizontal, vertical) = (
            u64::from(chroma_format == 1 || chroma_format == 2),
            u64::from(chroma_format == 1),
        );
        let step_x = 1u64 << horizontal;
        let step_y = (2 - u64::from(frame_mbs_only)) << vertical;
        let width = width_mbs * 16;
        let height = height_mbs * 16;
        let too_big = |value: u32, step: u64| u64::from(value) > limit / 4 / step;
        if too_big(left, step_x)
            || too_big(right, step_x)
            || too_big(top, step_y)
            || too_big(bottom, step_y)
            || (u64::from(left) + u64::from(right)) * step_x >= width
            || (u64::from(top) + u64::from(bottom)) * step_y >= height
        {
            return Err(SpsError("crop values invalid"));
        }
        display_size = (
            width - (u64::from(left) + u64::from(right)) * step_x,
            height - (u64::from(top) + u64::from(bottom)) * step_y,
        );
    }
    let mut vui = if bits.bit()? == 1 { Some(parse_vui(bits)?) } else { None };
    if bits.left() < 0 && !ignore_truncation {
        return Err(SpsError("SPS or VUI read past its end"));
    }
    // `h264_ps.c:552-553`: a sample aspect ratio without a denominator gets 1.
    if let Some(vui) = vui.as_mut().filter(|vui| vui.sar.1 == 0) {
        vui.sar.1 = 1;
    }
    let mb_width = u32::try_from(width_mbs).map_err(|_| SpsError("picture too wide"))?;
    let mb_height = u32::try_from(height_mbs).map_err(|_| SpsError("picture too tall"))?;
    Ok(StoredSps {
        sps: Sps {
            frame_mbs_only,
            vui,
            level_idc,
            ref_frame_count,
            mb_width,
            mb_height,
            display_size: (display_size.0 as u32, display_size.1 as u32),
        },
        id: sps_id,
        profile_idc,
        constraint_set_012,
        bit_depth_luma,
        chroma_format_idc: chroma_format,
    })
}

/// `ff_h264_decode_picture_parameter_set` (`h264_ps.c:696-838`) as far as it can refuse a PPS: its id and the SPS it
/// takes from `sets`. Nothing checks the end of the bits; a PPS cut short is read on in what follows it.
fn read_pps(bits: &mut Bits<'_>, sets: &ParamSets) -> Result<(u32, StoredSps), SpsError> {
    let pps_id = bits
        .ue_golomb()
        .filter(|&id| id < MAX_PPS_COUNT)
        .ok_or(SpsError("pps_id out of range"))?;
    let sps_id = bits.ue31()?;
    let sps = usize::try_from(sps_id)
        .ok()
        .and_then(|id| sets.sps.get(id).copied().flatten())
        .ok_or(SpsError("the PPS names an SPS that is not there"))?;
    // The SPS reader keeps 8 to 14 bits; 11 and 13 are "unimplemented" here (`h264_ps.c:735-741`).
    if matches!(sps.bit_depth_luma, 11 | 13) {
        return Err(SpsError("unimplemented luma bit depth"));
    }
    bits.skip(2)?; // entropy_coding_mode_flag, bottom_field_pic_order_in_frame_present_flag
    // `slice_group_count = get_ue_golomb(gb) + 1` is an `int`: an invalid code makes it negative, which is not above 1.
    if bits.ue_golomb().is_some_and(|minus1| minus1 > 0) {
        return Err(SpsError("flexible macroblock ordering"));
    }
    let references = (bits.ue_golomb(), bits.ue_golomb());
    if !matches!(references, (Some(l0), Some(l1)) if l0 < 32 && l1 < 32) {
        return Err(SpsError("reference overflow (pps)"));
    }
    bits.skip(3)?; // weighted_pred_flag, weighted_bipred_idc
    bits.se_golomb(); // pic_init_qp_minus26
    bits.se_golomb(); // pic_init_qs_minus26
    if !(-12..=12).contains(&bits.se_golomb()) {
        return Err(SpsError("chroma_qp_index_offset out of range"));
    }
    bits.skip(3)?; // deblocking_filter_control_present_flag, constrained_intra_pred_flag, redundant_pic_cnt_present_flag
    // `more_rbsp_data_in_pps`: Baseline, Main and Extended streams with a constraint flag have nothing more.
    let more = !(matches!(sps.profile_idc, 66 | 77 | 88) && sps.constraint_set_012);
    if bits.left() > 0 && more {
        let transform_8x8_mode = bits.bit()? == 1;
        if bits.bit()? == 1 {
            // pic_scaling_matrix_present_flag
            skip_scaling_matrices(bits, transform_8x8_mode, sps.chroma_format_idc)?;
        }
        if !(-12..=12).contains(&bits.se_golomb()) {
            return Err(SpsError("second_chroma_qp_index_offset out of range"));
        }
    }
    Ok((pps_id, sps))
}

/// The VUI parameters H.264 and HEVC share (`ff_h2645_decode_common_vui_params`): the aspect ratio, overscan, video signal
/// type and chroma sample location. `num_reorder_frames` and `pic_struct_present` are left at their defaults.
pub(crate) fn common_vui(bits: &mut Bits<'_>) -> Result<Vui, SpsError> {
    let mut sar = (0, 1);
    if bits.bit()? == 1 {
        let idc = bits.bits(8)?;
        if let Some(&known) = usize::try_from(idc).ok().and_then(|i| PIXEL_ASPECT.get(i)) {
            sar = known;
        } else if idc == EXTENDED_SAR {
            sar = (bits.bits(16)?, bits.bits(16)?);
        }
    }
    if bits.bit()? == 1 {
        bits.skip(1)?; // overscan_appropriate_flag
    }
    let mut vui = Vui {
        sar,
        video_signal_type_present: false,
        full_range: false,
        colour: None,
        pic_struct_present: false,
        chroma_location: 1,
        num_reorder_frames: None,
        bitstream_restriction: false,
        timing: None,
    };
    if bits.bit()? == 1 {
        vui.video_signal_type_present = true;
        bits.skip(3)?; // video_format
        vui.full_range = bits.bit()? == 1;
        if bits.bit()? == 1 {
            let (primaries, transfer, matrix) = (bits.bits(8)?, bits.bits(8)?, bits.bits(8)?);
            // Values FFmpeg has no name for (or marks reserved) become "unspecified".
            let valid = |value: u32, names: &[u32]| if names.contains(&value) { value as u8 } else { 2 };
            vui.colour = Some((
                valid(primaries, &[1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 22]),
                valid(transfer, &[1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18]),
                valid(matrix, &[0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17]),
            ));
        }
    }
    if bits.bit()? == 1 {
        let top = bits.ue31()?;
        bits.ue31()?; // chroma_sample_loc_type_bottom_field
        vui.chroma_location = if top <= 5 { top as u8 + 1 } else { 0 };
    }
    Ok(vui)
}

fn parse_vui(bits: &mut Bits<'_>) -> Result<Vui, SpsError> {
    let mut vui = common_vui(bits)?;
    // FFmpeg stops here when a further flag is set but fewer than 10 bits remain ("Truncated VUI").
    if bits.peek_bit() == 1 && bits.left() < 10 {
        return Ok(vui);
    }
    if bits.bit()? == 1 {
        let (units, scale) = (bits.bits(32)?, bits.bits(32)?);
        if units != 0 && scale != 0 {
            vui.timing = Some((units, scale));
        }
        bits.skip(1)?; // fixed_frame_rate_flag
    }
    let nal_hrd = bits.bit()? == 1;
    if nal_hrd {
        skip_hrd(bits)?;
    }
    let vcl_hrd = bits.bit()? == 1;
    if vcl_hrd {
        skip_hrd(bits)?;
    }
    if nal_hrd || vcl_hrd {
        bits.skip(1)?; // low_delay_hrd_flag
    }
    vui.pic_struct_present = bits.bit()? == 1;
    // The bitstream restriction (FFmpeg stops without error when exactly no bit is left; `h264_ps.c:171-196`).
    if bits.left() != 0 && bits.bit()? == 1 {
        bits.skip(1)?; // motion_vectors_over_pic_boundaries_flag
        for _ in 0..4 {
            bits.ue31()?; // max_bytes_per_pic_denom, max_bits_per_mb_denom, log2_max_mv_length_horizontal, vertical
        }
        let reorder = bits.ue31()?;
        bits.ue31()?; // max_dec_frame_buffering
        // Read past the end (`h264_ps.c:182-185`): FFmpeg resets `num_reorder_frames` and `bitstream_restriction_flag` to 0.
        if bits.left() >= 0 {
            if reorder > 16 {
                // `h264_ps.c:187-194`: "Clipping illegal num_reorder_frames" returns `AVERROR_INVALIDDATA`, causing
                // `decode_vui_parameters` and `ff_h264_decode_seq_parameter_set` (`h264_ps.c:520-523`) to fail on all
                // three attempts of `decode_extradata_ps` (`h264_parse.c:383-398`).
                return Err(SpsError("illegal num_reorder_frames"));
            }
            vui.bitstream_restriction = true;
            vui.num_reorder_frames = Some(reorder);
        }
    }
    Ok(vui)
}

fn skip_hrd(bits: &mut Bits<'_>) -> Result<(), SpsError> {
    let count = bits.ue31()? + 1;
    if count > MAX_CPB_COUNT {
        return Err(SpsError("cpb_count invalid"));
    }
    bits.skip(8)?; // bit_rate_scale, cpb_size_scale
    for _ in 0..count {
        // `h264_ps.c:120-121`: `get_ue_golomb_long(gb) + 1` never fails on 32 zero bits.
        bits.ue_long()?;
        bits.ue_long()?;
        bits.skip(1)?;
    }
    bits.skip(20)
}

/// Escapes `0x00 0x00 0x00..=0x03` sequences in an `avcC` parameter-set entry (`[len_hi, len_lo, nal..]`) as
/// `decode_extradata_ps_mp4` (`libavcodec/h264_parse.c:421-464`) does when retrying a failed `avcC` parameter set.
fn escape_mp4_ps_entry(buf: &[u8]) -> Option<Vec<u8>> {
    if buf.len() / 2 >= (usize::from(i16::MAX as u16) - 64) / 3 {
        return None;
    }
    let mut out = Vec::with_capacity(buf.len() * 3 / 2 + 4);
    let mut i = 0;
    while i < buf.len() {
        if let Some(&[b0, b1, b2]) = buf.get(i..i + 3) {
            let be24 = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
            if be24 <= 3 {
                out.extend_from_slice(&[0, 0, 3]);
                i += 2;
                continue;
            }
        }
        if let Some(&b) = buf.get(i) {
            out.push(b);
        }
        i += 1;
    }
    let new_len = u16::try_from(out.len().checked_sub(2)?).ok()?;
    out.get_mut(0..2)?.copy_from_slice(&new_len.to_be_bytes());
    Some(out)
}

/// `decode_extradata_ps_mp4` (`h264_parse.c:421-464`) for the entry of `size` bytes at the start of `buffer` (its
/// two-byte length, then the NAL): when the entry fails, the same bytes with `00 00 00..=03` escaped are read once
/// more, and whatever that gives stands. The call itself fails only for an entry too long to escape.
fn decode_extradata_ps_mp4(buffer: &[u8], size: usize, sets: &mut ParamSets) -> Result<(), SpsError> {
    if decode_extradata_ps(buffer, size, true, sets).is_ok() {
        return Ok(());
    }
    let entry = buffer.get(..size).ok_or(SpsError("avcC cut short"))?;
    let escaped = escape_mp4_ps_entry(entry).ok_or(SpsError("avcC escape overflow"))?;
    // "lorex.mp4 decodes ok even with extradata decoding failing": the second result is not looked at.
    let _ = decode_extradata_ps(&escaped, escaped.len(), true, sets);
    Ok(())
}

/// `ff_h264_decode_extradata` for an `avcC` record (`h264_parse.c:466-520`, the branch of a version byte of 1): the
/// SPS entries, then the PPS entries, each a two-byte length and a NAL.
///
/// # Errors
///
/// [`SpsError`] where FFmpeg fails on the whole record: fewer than 7 bytes, or an entry longer than what is left.
fn decode_extradata(record: &[u8]) -> Result<ParamSets, SpsError> {
    if record.len() < 7 {
        return Err(SpsError("avcC too short"));
    }
    // FFmpeg pads an extradata with zeros and reads the PPS count from there when the record ends after the SPS.
    let at = |i: usize| record.get(i).copied().unwrap_or(0);
    let entry_size = |p: usize| {
        let size = usize::from(u16::from_be_bytes([at(p), at(p.saturating_add(1))])) + 2;
        record.len().checked_sub(p).filter(|&left| size <= left).map(|_| size)
    };
    let mut sets = ParamSets::default();
    let mut p = 6usize;
    for _ in 0..at(5) & 0x1F {
        let size = entry_size(p).ok_or(SpsError("an SPS entry runs past the avcC"))?;
        decode_extradata_ps_mp4(record.get(p..).unwrap_or_default(), size, &mut sets)?;
        p += size;
    }
    let pps_count = at(p);
    p += 1;
    for _ in 0..pps_count {
        let size = entry_size(p).ok_or(SpsError("a PPS entry runs past the avcC"))?;
        decode_extradata_ps_mp4(record.get(p..).unwrap_or_default(), size, &mut sets)?;
        p += size;
    }
    Ok(sets)
}

/// The SPS of an `avcC` record: the one its PPS list refers to, as FFmpeg holds it after `ff_h264_decode_extradata`.
/// `Ok(None)` when the record states no SPS or several, or when its PPS entries refer to different ones (the stream's
/// active one is then not known from the record alone).
///
/// # Errors
///
/// [`SpsError`] when ffprobe would show nothing of an SPS for the stream (measured):
/// - the version byte is not 1: FFmpeg then looks for start codes in the record (`h264_parse.c:515-519`) and reads
///   the stream's packets the same way, so an `avcC` stream gives it no parameter set;
/// - FFmpeg fails on the whole record ([`decode_extradata`]): it is cut short, or damaged so that an entry runs past
///   its end;
/// - its one SPS is refused, or no PPS of the record is read: a slice reaches its SPS through a PPS, and without one
///   ffprobe prints `profile=unknown`.
pub fn sps_of_avcc(record: &[u8]) -> Result<Option<Sps>, SpsError> {
    let &version = record.first().ok_or(SpsError("avcC cut short"))?;
    if version != 1 {
        return Err(SpsError("avcC version is not 1"));
    }
    let count = record.get(5).map(|b| b & 0x1F).ok_or(SpsError("avcC cut short"))?;
    if count != 1 {
        return Ok(None);
    }
    let sets = decode_extradata(record)?;
    let mut referred = sets.pps.iter().map(|&(_, sps)| sps);
    let first = referred.next().ok_or(SpsError("no PPS of the avcC refers to an SPS"))?;
    Ok(referred.all(|sps| sps == first).then_some(first.sps))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ue31` on a 9-bit window followed by ones, against `ff_golomb_vlc_len` and `ff_ue_golomb_vlc_code` (`golomb.c`):
    /// (window, bits taken, value).
    #[test]
    fn ue31_follows_ffmpegs_tables() {
        for (window, taken, value) in [
            (0u16, 19, 32),
            (1, 17, 32),
            (4, 13, 32),
            (8, 11, 31),
            (9, 11, 32),
            (16, 9, 15),
            (31, 9, 30),
            (32, 7, 7),
            (63, 7, 14),
            (64, 5, 3),
            (128, 3, 1),
            (192, 3, 2),
            (256, 1, 0),
            (511, 1, 0),
        ] {
            let data = [(window >> 1) as u8, (((window & 1) << 7) as u8) | 0x7F, 0xFF, 0xFF];
            let mut bits = Bits::ffmpeg(&data, 32);
            assert_eq!(bits.ue31(), Ok(value), "window {window}");
            assert_eq!(bits.at, taken, "window {window}");
        }
    }

    #[test]
    fn ue_short_refuses_more_than_twelve_leading_zeros() {
        let data = [0x00, 0x08, 0xFF, 0xFF]; // 12 zeros, then 1
        assert_eq!(Bits::ffmpeg(&data, 32).ue_short(), Ok((1 << 12) - 1 + 0b0001_1111_1111));
        let data = [0x00, 0x04, 0xFF, 0xFF]; // 13 zeros
        assert!(Bits::ffmpeg(&data, 32).ue_short().is_err());
    }

    #[test]
    fn ffmpeg_reader_stops_eight_bits_past_the_end_and_reads_on() {
        let data = [0b1010_0000];
        let mut bits = Bits::ffmpeg(&data, 3);
        assert_eq!(bits.bits(3), Ok(0b101));
        assert_eq!(bits.left(), 0);
        assert_eq!(bits.bits(20), Ok(0));
        assert_eq!(bits.left(), -8);
        let mut strict = Bits::new(&data);
        assert!(strict.bits(9).is_err());
    }

    /// `h264_ps.c`'s depth for an SPS without a bitstream restriction.
    #[test]
    fn derived_num_reorder_frames_follows_the_level_table() {
        let sps = |level_idc, ref_frame_count, mb_width, mb_height, vui| Sps {
            frame_mbs_only: true,
            vui,
            level_idc,
            ref_frame_count,
            mb_width,
            mb_height,
            display_size: (mb_width * 16, mb_height * 16),
        };
        // 1080p at level 4.0: 32768 / (120 × 68) = 4.
        assert_eq!(sps(40, 4, 120, 68, None).derived_num_reorder_frames(), Some(4));
        // 320×180 at level 1.2: 2376 / (20 × 12) = 9; a level not in the table: 15.
        assert_eq!(sps(12, 3, 20, 12, None).derived_num_reorder_frames(), Some(9));
        assert_eq!(sps(9, 3, 20, 12, None).derived_num_reorder_frames(), Some(15));
        // No reference frames: nothing derived (the depth stays 0).
        assert_eq!(sps(40, 0, 120, 68, None).derived_num_reorder_frames(), None);
        // A stated restriction: nothing derived.
        let stated = Vui {
            sar: (1, 1),
            video_signal_type_present: false,
            full_range: false,
            colour: None,
            pic_struct_present: false,
            chroma_location: 1,
            num_reorder_frames: Some(2),
            bitstream_restriction: true,
            timing: None,
        };
        assert_eq!(sps(40, 4, 120, 68, Some(stated)).derived_num_reorder_frames(), None);
        let unstated = Vui {
            num_reorder_frames: None,
            bitstream_restriction: false,
            ..stated
        };
        assert_eq!(
            sps(40, 4, 120, 68, Some(unstated)).derived_num_reorder_frames(),
            Some(4)
        );
    }

    #[test]
    fn ue_golomb_takes_what_ffmpegs_reader_takes() {
        // Up to four leading zeros: the table.
        let mut bits = Bits::ffmpeg(&[0b0010_1000, 0xFF, 0xFF, 0xFF, 0xFF], 40);
        assert_eq!((bits.ue_golomb(), bits.at), (Some(4), 5));
        // Twelve leading zeros are the longest valid code.
        let mut bits = Bits::ffmpeg(&[0x00, 0x08, 0xFF, 0xFF, 0xFF], 40);
        assert_eq!((bits.ue_golomb(), bits.at), (Some((1 << 12) - 1 + 0b1_1111_1111), 25));
        // Thirteen are refused after 27 bits; an empty cache after 63, which the reader stops 8 bits past the end.
        let mut bits = Bits::ffmpeg(&[0x00, 0x04, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], 72);
        assert_eq!((bits.ue_golomb(), bits.at), (None, 27));
        let mut bits = Bits::ffmpeg(&[0; 12], 96);
        assert_eq!((bits.ue_golomb(), bits.at), (None, 63));
        let mut bits = Bits::ffmpeg(&[0; 12], 16);
        assert_eq!((bits.ue_golomb(), bits.at), (None, 24));
    }

    #[test]
    fn se_golomb_follows_ffmpegs_arithmetic() {
        for (data, value, taken) in [
            ([0b1000_0000u8, 0, 0, 0, 0, 0], 0, 1),
            ([0b0100_0000, 0, 0, 0, 0, 0], 1, 3),
            ([0b0110_0000, 0, 0, 0, 0, 0], -1, 3),
            ([0b0000_1001, 0b1000_0000, 0, 0, 0, 0], -9, 9),
            // Five leading zeros leave the table: 000001 00001 is the code 33, an odd one, so minus its half.
            ([0b0000_0100, 0b0010_0000, 0, 0, 0, 0], -16, 11),
            ([0b0000_0100, 0b0100_0000, 0, 0, 0, 0], 17, 11),
        ] {
            let mut bits = Bits::ffmpeg(&data, 48);
            assert_eq!((bits.se_golomb(), bits.at), (value, taken), "{data:02x?}");
        }
        // No bit set in the cache: FFmpeg takes 63 bits and gives 0, where a strict reader would refuse the code.
        let mut bits = Bits::ffmpeg(&[0; 12], 96);
        assert_eq!((bits.se_golomb(), bits.at), (0, 63));
    }

    #[test]
    fn se_long_takes_any_code() {
        let mut bits = Bits::ffmpeg(&[0b0100_0000, 0], 16);
        assert_eq!(bits.se_long(), Ok(1));
        let mut bits = Bits::ffmpeg(&[0b0110_0000, 0], 16);
        assert_eq!(bits.se_long(), Ok(-1));
        // 31 zeros, then 32 ones: the code 0xFFFF_FFFF minus 1 is even, so the value is its negated half.
        let mut bits = Bits::ffmpeg(&[0, 0, 0, 1, 0xFF, 0xFF, 0xFF, 0xFF], 64);
        assert_eq!(bits.se_long(), Ok(-0x7FFF_FFFF));
        // 32 zero bits: `get_ue_golomb_long` gives 0xFFFF_FFFF, which maps to `INT32_MIN` (the value the SPS refuses).
        let mut bits = Bits::ffmpeg(&[0; 12], 96);
        assert_eq!(bits.se_long(), Ok(i32::MIN));
    }
}
