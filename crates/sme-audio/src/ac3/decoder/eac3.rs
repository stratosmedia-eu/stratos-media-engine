// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Bartlomiej Wolowiec <bartek.wolowiec@gmail.com>
// Copyright (c) 2008 Justin Ruggles
// Copyright (c) 2006 Kartikey Mahendra BHATT (bhattkm at gmail dot com)
// Copyright (c) 2007-2008 Bartlomiej Wolowiec <bartek.wolowiec@gmail.com>
// Copyright (c) 2007 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported to Rust (float decoder only, like FFmpeg's), 2026-10-30.
// Derived from: ffmpeg/libavcodec/eac3dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3dec_data.c @ 1041abdc962f
//! The E-AC-3 parts of the decoder (`eac3dec.c` and the `eac3` branches of `ac3dec.c`): the audio frame syntax
//! after the bit stream information, adaptive hybrid transform (AHT) mantissas, spectral extension (SPX) and the
//! state they need. Enhanced coupling is refused, as in FFmpeg ("TODO: parse enhanced coupling strategy info").

use super::{Backend, Core, INTERNAL, at, at_mut};
use crate::ac3::Ac3Error;
use crate::ac3::bits::BitReader;
use crate::ac3::dec_data::{DEFAULT_SPX_BAND_STRUCT, SPX_MAX_BANDS, ungroup_3_in_5_bits};
use crate::ac3::defs::{AC3_MAX_COEFS, CPL_CH, EAC3_SR_CODE_REDUCED, EXP_REUSE, Eac3FrameType};
use crate::ac3::eac3_data::{
    BITS_VS_HEBAP, FRM_EXPSTR, GAQ_REMAP_1, GAQ_REMAP_2_4_A, GAQ_REMAP_2_4_B, SPX_ATTEN_TAB, mantissa_vq,
};
use crate::ac3::header::FrameHeader;
use crate::ac3::tab::{DB_PER_BIT_TAB, FAST_DECAY_TAB, FLOOR_TAB, SLOW_DECAY_TAB, SLOW_GAIN_TAB};

/// Coded channels including coupling.
const CHANNEL_SLOTS: usize = super::CHANNEL_SLOTS;
/// Blocks per frame that carry AHT mantissas (`AC3_MAX_BLOCKS`).
const AHT_BLOCKS: usize = 6;

/// `lrint(M_SQRT2*cos(2*M_PI/12)*(1<<23))`
const COEFF_0: i64 = 10_273_905;
/// `lrint(M_SQRT2*cos(0*M_PI/12)*(1<<23))`
const COEFF_1: i64 = 11_863_283;
/// `lrint(M_SQRT2*cos(5*M_PI/12)*(1<<23))`
const COEFF_2: i64 = 3_070_444;

/// Why an E-AC-3 frame header could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeaderStop {
    /// A valid stream the decoder does not handle (FFmpeg: `AVERROR_PATCHWELCOME`).
    Unsupported(&'static str),
    /// A broken header.
    Bad(Ac3Error),
}

impl From<Ac3Error> for HeaderStop {
    fn from(e: Ac3Error) -> Self {
        Self::Bad(e)
    }
}

/// The state of the E-AC-3 syntax: switches that AC-3 fixes, what the frame header says about each block, spectral
/// extension and the AHT pre-mantissas.
#[derive(Clone)]
pub(super) struct State {
    /// The frame being decoded is E-AC-3 (`eac3`).
    pub eac3: bool,
    /// Frame type of the frame being decoded.
    pub frame_type: Eac3FrameType,
    /// SNR offset strategy (`snroffststr`): 0 per frame, 1 shared in block 0, 2 per block.
    pub snr_offset_strategy: u8,
    /// Block switch flags are in the blocks (`blkswe`).
    pub block_switch_syntax: bool,
    /// Dither flags are in the blocks (`dithflage`).
    pub dither_flag_syntax: bool,
    /// Bit allocation parameters are in the blocks (`bamode`).
    pub bit_allocation_syntax: bool,
    /// Fast gain codes are in the blocks (`frmfgaincode`).
    pub fast_gain_syntax: bool,
    /// Delta bit allocation is in the blocks (`dbaflde`).
    pub dba_syntax: bool,
    /// Skip fields are in the blocks (`skipflde`).
    pub skip_syntax: bool,
    /// The block carries a coupling strategy (`cplstre`).
    pub cpl_strategy_exists: [bool; 6],
    /// The channel uses AHT (`chahtinu`).
    pub channel_uses_aht: [bool; CHANNEL_SLOTS],
    /// Spectral extension is in use (`spxinu`).
    pub spx_in_use: bool,
    /// The channel uses spectral extension (`chinspx`).
    pub channel_uses_spx: [bool; CHANNEL_SLOTS],
    /// Spectral extension attenuation code, -1 for none (`spxattencod`).
    pub spx_atten_code: [i8; CHANNEL_SLOTS],
    /// First bin of the extension region (`spxstrtf`).
    pub spx_src_start_freq: usize,
    /// End of the extension region (`spxendf`).
    pub spx_dst_end_freq: usize,
    /// First bin copied into the extension region (`copystartmant`).
    pub spx_dst_start_freq: usize,
    /// Number of spectral extension bands (`nspxbnds`).
    pub num_spx_bands: usize,
    /// Band structure of the extension region.
    pub spx_band_struct: [u8; SPX_MAX_BANDS],
    /// Bins in each extension band.
    pub spx_band_sizes: [u8; SPX_MAX_BANDS],
    /// The next spectral extension coordinates of the channel are the first (`firstspxcos`).
    pub first_spx_coords: [bool; CHANNEL_SLOTS],
    /// Noise blending factor of each band (`nblendfact` times the coordinate).
    pub spx_noise_blend: [[f32; SPX_MAX_BANDS]; CHANNEL_SLOTS],
    /// Signal blending factor of each band (`sblendfact` times the coordinate).
    pub spx_signal_blend: [[f32; SPX_MAX_BANDS]; CHANNEL_SLOTS],
    /// Mantissas of the six blocks before the inverse transform, per channel and bin.
    pub pre_mantissa: Vec<[[i32; AHT_BLOCKS]; AC3_MAX_COEFS]>,
    /// Custom channel map of a dependent substream (`chanmap`).
    pub channel_map: u16,
}

impl State {
    /// The state after a flush.
    pub(super) fn new() -> Self {
        Self {
            eac3: false,
            frame_type: Eac3FrameType::Independent,
            snr_offset_strategy: 2,
            block_switch_syntax: true,
            dither_flag_syntax: true,
            bit_allocation_syntax: true,
            fast_gain_syntax: false,
            dba_syntax: true,
            skip_syntax: true,
            cpl_strategy_exists: [false; 6],
            channel_uses_aht: [false; CHANNEL_SLOTS],
            spx_in_use: false,
            channel_uses_spx: [false; CHANNEL_SLOTS],
            spx_atten_code: [-1; CHANNEL_SLOTS],
            spx_src_start_freq: 0,
            spx_dst_end_freq: 0,
            spx_dst_start_freq: 0,
            num_spx_bands: 0,
            spx_band_struct: [0; SPX_MAX_BANDS],
            spx_band_sizes: [0; SPX_MAX_BANDS],
            first_spx_coords: [true; CHANNEL_SLOTS],
            spx_noise_blend: [[0.0; SPX_MAX_BANDS]; CHANNEL_SLOTS],
            spx_signal_blend: [[0.0; SPX_MAX_BANDS]; CHANNEL_SLOTS],
            pre_mantissa: vec![[[0; AHT_BLOCKS]; AC3_MAX_COEFS]; CHANNEL_SLOTS],
            channel_map: 0,
        }
    }

    /// The syntax of a plain AC-3 frame (the `bitstream_id <= 10` branch of `parse_frame_header`).
    pub(super) fn set_ac3_syntax(&mut self) {
        self.eac3 = false;
        self.snr_offset_strategy = 2;
        self.block_switch_syntax = true;
        self.dither_flag_syntax = true;
        self.bit_allocation_syntax = true;
        self.fast_gain_syntax = false;
        self.dba_syntax = true;
        self.skip_syntax = true;
        self.channel_uses_aht = [false; CHANNEL_SLOTS];
    }
}

/// Calculates the 6-point inverse DCT of the pre-mantissas, all in 24-bit fixed point (`idct6`).
fn idct6(pre_mant: &mut [i32; AHT_BLOCKS]) {
    let [p0, p1, p2, p3, p4, p5] = *pre_mant;
    let odd1 = p1.wrapping_sub(p3).wrapping_sub(p5);

    // the products are 64-bit in C (`int` times `long long`) and the shifted result narrows back to `int`
    let even2 = ((i64::from(p2) * COEFF_0) >> 23) as i32;
    let tmp = ((i64::from(p4) * COEFF_1) >> 23) as i32;
    let odd0 = ((i64::from(p1.wrapping_add(p5)) * COEFF_2) >> 23) as i32;

    let even0 = p0.wrapping_add(tmp >> 1);
    let even1 = p0.wrapping_sub(tmp);

    let tmp = even0;
    let even0 = tmp.wrapping_add(even2);
    let even2 = tmp.wrapping_sub(even2);

    let tmp = odd0;
    let odd0 = tmp.wrapping_add(p1).wrapping_add(p3);
    let odd2 = tmp.wrapping_add(p5).wrapping_sub(p3);

    *pre_mant = [
        even0.wrapping_add(odd0),
        even1.wrapping_add(odd1),
        even2.wrapping_add(odd2),
        even2.wrapping_sub(odd2),
        even1.wrapping_sub(odd1),
        even0.wrapping_sub(odd0),
    ];
}

impl<B: Backend> Core<B> {
    /// The audio frame syntax of an E-AC-3 frame after the bit stream information (`ff_eac3_parse_header`).
    pub(super) fn parse_eac3_header(&mut self, gbc: &mut BitReader<'_>, hdr: &FrameHeader) -> Result<(), HeaderStop> {
        // An E-AC-3 stream can have several independent streams, each with dependent streams that add or replace
        // channels. The header parser has refused reserved frame types and substreams other than 0 already.
        if self.bit_alloc_params.sr_code == usize::from(EAC3_SR_CODE_REDUCED) {
            // the specification does not say how bit allocation handles reduced sample rates
            return Err(HeaderStop::Unsupported("reduced sampling rate"));
        }
        self.e.channel_map = hdr.channel_map;

        let num_blocks = self.num_blocks;
        let (ac3_exponent_strategy, parse_aht_info) = if num_blocks == 6 {
            (gbc.flag()?, gbc.flag()?)
        } else {
            // less than 6 blocks: AC-3-style exponent strategy syntax and no AHT
            (true, false)
        };

        self.e.snr_offset_strategy = gbc.get(2)? as u8;
        let parse_transient_proc_info = gbc.flag()?;

        self.e.block_switch_syntax = gbc.flag()?;
        if !self.e.block_switch_syntax {
            for chan in &mut self.chans {
                chan.block_switch = false;
            }
        }

        self.e.dither_flag_syntax = gbc.flag()?;
        if !self.e.dither_flag_syntax {
            for ch in 1..=self.fbw_channels {
                at_mut(&mut self.chans, ch)?.dither = true;
            }
        }
        at_mut(&mut self.chans, CPL_CH)?.dither = false;
        let lfe_ch = self.lfe_ch;
        at_mut(&mut self.chans, lfe_ch)?.dither = false;

        self.e.bit_allocation_syntax = gbc.flag()?;
        if !self.e.bit_allocation_syntax {
            // default bit allocation parameters
            let p = &mut self.bit_alloc_params;
            p.slow_decay = i32::from(*at(&SLOW_DECAY_TAB, 2)?);
            p.fast_decay = i32::from(*at(&FAST_DECAY_TAB, 1)?);
            p.slow_gain = i32::from(*at(&SLOW_GAIN_TAB, 1)?);
            p.db_per_bit = i32::from(*at(&DB_PER_BIT_TAB, 2)?);
            p.floor = i32::from(*at(&FLOOR_TAB, 7)?);
        }

        self.e.fast_gain_syntax = gbc.flag()?;
        self.e.dba_syntax = gbc.flag()?;
        self.e.skip_syntax = gbc.flag()?;
        let parse_spx_atten_data = gbc.flag()?;

        // coupling strategy occurrence and coupling use per block
        let mut num_cpl_blocks = 0;
        if self.channel_mode > 1 {
            for blk in 0..num_blocks {
                let exists = blk == 0 || gbc.flag()?;
                *at_mut(&mut self.e.cpl_strategy_exists, blk)? = exists;
                let in_use = if exists {
                    gbc.flag()?
                } else {
                    *at(&self.cpl_in_use, blk - 1)?
                };
                *at_mut(&mut self.cpl_in_use, blk)? = in_use;
                num_cpl_blocks += usize::from(in_use);
            }
        } else {
            self.cpl_in_use = [false; 6];
        }

        // exponent strategy data
        if ac3_exponent_strategy {
            // AC-3-style exponent strategy syntax
            for blk in 0..num_blocks {
                let first = usize::from(!*at(&self.cpl_in_use, blk)?);
                for ch in first..=self.fbw_channels {
                    *at_mut(at_mut(&mut self.exp_strategy, blk)?, ch)? = gbc.get(2)? as u8;
                }
            }
        } else {
            // LUT-based exponent strategy syntax
            let first = usize::from(!(self.channel_mode > 1 && num_cpl_blocks != 0));
            for ch in first..=self.fbw_channels {
                let frmchexpstr = gbc.get(5)? as usize;
                let row = at(&FRM_EXPSTR, frmchexpstr)?;
                for blk in 0..6 {
                    *at_mut(at_mut(&mut self.exp_strategy, blk)?, ch)? = *at(row, blk)?;
                }
            }
        }
        // LFE exponent strategy
        if self.lfe_on {
            for blk in 0..num_blocks {
                *at_mut(at_mut(&mut self.exp_strategy, blk)?, lfe_ch)? = u8::from(gbc.flag()?);
            }
        }
        // original exponent strategies if this stream was converted from AC-3
        if hdr.frame_type == Eac3FrameType::Independent && (num_blocks == 6 || gbc.flag()?) {
            gbc.skip(5 * self.fbw_channels)?;
        }

        // determine which channels use AHT
        self.e.channel_uses_aht = [false; CHANNEL_SLOTS];
        if parse_aht_info {
            // For AHT, all non-zero blocks must reuse the exponents of the first block. For AHT in the coupling
            // channel, all blocks must use coupling and the same coupling strategy.
            for ch in usize::from(num_cpl_blocks != 6)..=self.channels {
                let mut use_aht = true;
                for blk in 1..6 {
                    if *at(at(&self.exp_strategy, blk)?, ch)? != EXP_REUSE
                        || (ch == 0 && *at(&self.e.cpl_strategy_exists, blk)?)
                    {
                        use_aht = false;
                        break;
                    }
                }
                *at_mut(&mut self.e.channel_uses_aht, ch)? = use_aht && gbc.flag()?;
            }
        }

        // per-frame SNR offset
        if self.e.snr_offset_strategy == 0 {
            let csnroffst = (gbc.get(6)? as i32 - 15) << 4;
            let snroffst = (csnroffst + gbc.get(4)? as i32) << 2;
            for ch in 0..=self.channels {
                at_mut(&mut self.chans, ch)?.snr_offset = snroffst;
            }
        }

        // transient pre-noise processing data
        if parse_transient_proc_info {
            for _ in 1..=self.fbw_channels {
                if gbc.flag()? {
                    gbc.skip(10)?; // transient processing location
                    gbc.skip(8)?; // transient processing length
                }
            }
        }

        // spectral extension attenuation data
        for ch in 1..=self.fbw_channels {
            *at_mut(&mut self.e.spx_atten_code, ch)? = if parse_spx_atten_data && gbc.flag()? {
                gbc.get(5)? as i8
            } else {
                -1
            };
        }

        // block start information
        if num_blocks > 1 && gbc.flag()? {
            // nblkstrtbits = (numblks - 1) * (4 + ceiling(log2(words_per_frame))); the offsets of the blocks, unused
            let log2 = usize::from(hdr.frame_size)
                .saturating_sub(2)
                .checked_ilog2()
                .unwrap_or(0) as usize;
            gbc.skip((num_blocks - 1) * (4 + log2))?;
        }

        // syntax state initialization
        for ch in 1..=self.fbw_channels {
            *at_mut(&mut self.e.first_spx_coords, ch)? = true;
            at_mut(&mut self.chans, ch)?.first_cpl_coords = true;
        }
        self.first_cpl_leak = true;
        Ok(())
    }

    /// Decodes the AHT mantissas of all six blocks of a channel (`ff_eac3_decode_transform_coeffs_aht_ch`).
    pub(super) fn decode_aht_ch(&mut self, gbc: &mut BitReader<'_>, ch: usize) -> Result<(), Ac3Error> {
        let gaq_mode = gbc.get(2)?;
        let end_bap: u8 = if gaq_mode < 2 { 12 } else { 17 };
        let (start, end) = {
            let chan = at(&self.chans, ch)?;
            (chan.start_freq, chan.end_freq)
        };
        let baps: Vec<u8> = at(&self.chans, ch)?.bap.get(start..end).ok_or(INTERNAL)?.to_vec();

        // if GAQ gain is used, decode gain codes for bins with hebap between 8 and end_bap
        let mut gaq_gain = [0_u8; AC3_MAX_COEFS + 3];
        let mut gs = 0;
        if gaq_mode == 1 || gaq_mode == 2 {
            // 1-bit GAQ gain codes
            for &bap in &baps {
                if bap > 7 && bap < end_bap {
                    *at_mut(&mut gaq_gain, gs)? = u8::from(gbc.flag()?) << (gaq_mode - 1);
                    gs += 1;
                }
            }
        } else if gaq_mode == 3 {
            // 1.67-bit GAQ gain codes (3 codes in 5 bits)
            let mut gc = 2;
            for &bap in &baps {
                if bap > 7 && bap < 17 {
                    let was = gc;
                    gc += 1;
                    if was == 2 {
                        // a group code above 26 is out of range in the specification; FFmpeg warns and uses 26
                        let group_code = (gbc.get(5)? as usize).min(26);
                        let group = ungroup_3_in_5_bits(group_code).ok_or(INTERNAL)?;
                        for g in group {
                            *at_mut(&mut gaq_gain, gs)? = g;
                            gs += 1;
                        }
                        gc = 0;
                    }
                }
            }
        }

        let mut gs = 0;
        for (idx, &hebap) in baps.iter().enumerate() {
            let bin = start + idx;
            let bits = u32::from(*at(&BITS_VS_HEBAP, usize::from(hebap))?);
            let mut pre = [0_i32; AHT_BLOCKS];
            if hebap == 0 {
                // zero-mantissa dithering
                for p in &mut pre {
                    *p = (self.dither.get() & 0x7F_FFFF) as i32 - 0x40_0000;
                }
            } else if hebap < 8 {
                // vector quantization
                let v = gbc.get(bits)? as usize;
                let rows = mantissa_vq(usize::from(hebap)).ok_or(INTERNAL)?;
                let row = at(rows, v)?;
                for (p, &m) in pre.iter_mut().zip(row) {
                    *p = i32::from(m) * (1 << 8);
                }
            } else {
                // gain adaptive quantization
                let log_gain = if gaq_mode != 0 && hebap < end_bap {
                    let g = u32::from(*at(&gaq_gain, gs)?);
                    gs += 1;
                    g
                } else {
                    0
                };
                let gbits = bits - log_gain;
                let table_row = usize::from(hebap) - 8;
                for p in &mut pre {
                    let mut mant = gbc.get_signed(gbits)?;
                    if log_gain != 0 && mant == -(1 << (gbits - 1)) {
                        // large mantissa
                        let mbits = bits - (2 - log_gain);
                        mant = gbc.get_signed(mbits)?;
                        mant = ((mant as u32) << (23 - (mbits - 1))) as i32;
                        // remap the mantissa to correct for asymmetric quantization
                        let b: i32 = if mant >= 0 {
                            1 << (23 - log_gain)
                        } else {
                            let remap = *at(at(&GAQ_REMAP_2_4_B, table_row)?, log_gain as usize - 1)?;
                            i32::from(remap) * (1 << 8)
                        };
                        let a = *at(at(&GAQ_REMAP_2_4_A, table_row)?, log_gain as usize - 1)?;
                        mant = mant
                            .wrapping_add(((i64::from(a) * i64::from(mant)) >> 15) as i32)
                            .wrapping_add(b);
                    } else {
                        // small mantissa, no GAQ, or Gk=1
                        mant = mant.wrapping_mul(1 << (24 - bits));
                        if log_gain == 0 {
                            // remap the mantissa for no GAQ or Gk=1
                            let remap = *at(&GAQ_REMAP_1, table_row)?;
                            mant = mant.wrapping_add(((i64::from(remap) * i64::from(mant)) >> 15) as i32);
                        }
                    }
                    *p = mant;
                }
            }
            idct6(&mut pre);
            *at_mut(at_mut(&mut self.e.pre_mantissa, ch)?, bin)? = pre;
        }
        Ok(())
    }

    /// Reads the spectral extension strategy of a block (`spx_strategy`).
    pub(super) fn spx_strategy(&mut self, gbc: &mut BitReader<'_>, blk: usize) -> Result<(), Ac3Error> {
        // determine which channels use spx
        if self.channel_mode == 1 {
            *at_mut(&mut self.e.channel_uses_spx, 1)? = true;
        } else {
            let mut bits = gbc.get(self.fbw_channels as u32)?;
            for ch in (1..=self.fbw_channels).rev() {
                *at_mut(&mut self.e.channel_uses_spx, ch)? = bits & 1 != 0;
                bits >>= 1;
            }
        }

        // the frequency bins of the spx copy region and the spx start and end subbands
        let dst_start = gbc.get(2)? as usize;
        let mut start_subband = gbc.get(3)? as usize + 2;
        if start_subband > 7 {
            start_subband += start_subband - 7;
        }
        let mut end_subband = gbc.get(3)? as usize + 5;
        if end_subband > 7 {
            end_subband += end_subband - 7;
        }
        let dst_start_freq = dst_start * 12 + 25;
        let src_start_freq = start_subband * 12 + 25;
        let dst_end_freq = end_subband * 12 + 25;

        if start_subband >= end_subband {
            return Err(Ac3Error::new("invalid spectral extension range"));
        }
        if dst_start_freq >= src_start_freq {
            return Err(Ac3Error::new("invalid spectral extension copy start bin"));
        }
        self.e.spx_dst_start_freq = dst_start_freq;
        self.e.spx_src_start_freq = src_start_freq;
        self.e.spx_dst_end_freq = dst_end_freq;

        let mut struct_ = self.e.spx_band_struct;
        let (bands, sizes) = super::decode_band_structure(
            gbc,
            blk,
            true,
            start_subband,
            end_subband,
            &DEFAULT_SPX_BAND_STRUCT,
            &mut struct_,
        )?;
        self.e.spx_band_struct = struct_;
        self.e.num_spx_bands = bands;
        self.e.spx_band_sizes = [0; SPX_MAX_BANDS];
        for (dst, &src) in self.e.spx_band_sizes.iter_mut().zip(sizes.iter().take(bands)) {
            *dst = src;
        }
        Ok(())
    }

    /// Reads the spectral extension coordinates of a block (`spx_coordinates`, float).
    pub(super) fn spx_coordinates(&mut self, gbc: &mut BitReader<'_>) -> Result<(), Ac3Error> {
        for ch in 1..=self.fbw_channels {
            if !*at(&self.e.channel_uses_spx, ch)? {
                *at_mut(&mut self.e.first_spx_coords, ch)? = true;
                continue;
            }
            if *at(&self.e.first_spx_coords, ch)? || gbc.flag()? {
                *at_mut(&mut self.e.first_spx_coords, ch)? = false;
                let spx_blend = gbc.get(5)? as f32 * (1.0_f32 / 32.0);
                let master_spx_coord = gbc.get(2)? as i32 * 3;
                let mut bin = self.e.spx_src_start_freq;
                for bnd in 0..self.e.num_spx_bands {
                    let bandsize = usize::from(*at(&self.e.spx_band_sizes, bnd)?);
                    // calculate blending factors
                    let nratio =
                        (((bin + (bandsize >> 1)) as f32) / self.e.spx_dst_end_freq as f32 - spx_blend).clamp(0.0, 1.0);
                    // noise is scaled by sqrt(3) to give unity variance
                    let nblend = (3.0_f32 * nratio).sqrt();
                    let sblend = (1.0_f32 - nratio).sqrt();
                    bin += bandsize;

                    // decode spx coordinates
                    let spx_coord_exp = gbc.get(4)? as i32;
                    let mut spx_coord_mant = gbc.get(2)? as i32;
                    if spx_coord_exp == 15 {
                        spx_coord_mant <<= 1;
                    } else {
                        spx_coord_mant += 4;
                    }
                    spx_coord_mant <<= 25 - spx_coord_exp - master_spx_coord;

                    // multiply noise and signal blending factors by the spx coordinate
                    let spx_coord = spx_coord_mant as f32 * (1.0_f32 / (1 << 23) as f32);
                    *at_mut(at_mut(&mut self.e.spx_noise_blend, ch)?, bnd)? = nblend * spx_coord;
                    *at_mut(at_mut(&mut self.e.spx_signal_blend, ch)?, bnd)? = sblend * spx_coord;
                }
            }
        }
        Ok(())
    }

    /// Applies spectral extension to the high frequency bins of the scaled coefficients
    /// (`ff_eac3_apply_spectral_extension`).
    pub(super) fn apply_spectral_extension(&mut self) -> Result<(), Ac3Error> {
        let e = &self.e;
        let mut wrapflag = [false; SPX_MAX_BANDS];
        wrapflag[0] = true;
        let mut copy_sizes = [0_usize; 2 * SPX_MAX_BANDS + 2];
        let mut num_copy_sections = 0;

        // copy index mapping table; wrap flags apply a notch filter at the wrap points later on
        let mut bin = e.spx_dst_start_freq;
        for bnd in 0..e.num_spx_bands {
            let bandsize = usize::from(*at(&e.spx_band_sizes, bnd)?);
            if bin + bandsize > e.spx_src_start_freq {
                *at_mut(&mut copy_sizes, num_copy_sections)? = bin - e.spx_dst_start_freq;
                num_copy_sections += 1;
                bin = e.spx_dst_start_freq;
                *at_mut(&mut wrapflag, bnd)? = true;
            }
            let mut i = 0;
            while i < bandsize {
                if bin == e.spx_src_start_freq {
                    *at_mut(&mut copy_sizes, num_copy_sections)? = bin - e.spx_dst_start_freq;
                    num_copy_sections += 1;
                    bin = e.spx_dst_start_freq;
                }
                let copysize = (bandsize - i).min(e.spx_src_start_freq - bin);
                if copysize == 0 {
                    return Err(INTERNAL);
                }
                bin += copysize;
                i += copysize;
            }
        }
        *at_mut(&mut copy_sizes, num_copy_sections)? = bin - e.spx_dst_start_freq;
        num_copy_sections += 1;

        for ch in 1..=self.fbw_channels {
            if !*at(&self.e.channel_uses_spx, ch)? {
                continue;
            }
            let e = &self.e;
            let coeffs = B::spx_view(at_mut(&mut self.coef, ch)?).ok_or(INTERNAL)?;

            // copy coefficients from normal bands to extension bands
            let mut bin = e.spx_src_start_freq;
            for &size in copy_sizes.iter().take(num_copy_sections) {
                let src = e.spx_dst_start_freq;
                if bin + size > coeffs.len() || src + size > coeffs.len() {
                    return Err(INTERNAL);
                }
                coeffs.copy_within(src..src + size, bin);
                bin += size;
            }

            // RMS energy of each spx band
            let mut rms_energy = [0.0_f32; SPX_MAX_BANDS];
            let mut bin = e.spx_src_start_freq;
            for bnd in 0..e.num_spx_bands {
                let bandsize = usize::from(*at(&e.spx_band_sizes, bnd)?);
                let mut accum = 0.0_f32;
                for _ in 0..bandsize {
                    let coeff = *at(coeffs, bin)?;
                    bin += 1;
                    accum += coeff * coeff;
                }
                *at_mut(&mut rms_energy, bnd)? = (accum / bandsize as f32).sqrt();
            }

            // notch filter at the transitions between normal and extension bands and at all wrap points
            if let Ok(code) = usize::try_from(*at(&e.spx_atten_code, ch)?) {
                let atten = at(&SPX_ATTEN_TAB, code)?;
                let mut bin = e.spx_src_start_freq - 2;
                for bnd in 0..e.num_spx_bands {
                    if *at(&wrapflag, bnd)? {
                        let five = coeffs.get_mut(bin..bin + 5).ok_or(INTERNAL)?;
                        let factors = [atten[0], atten[1], atten[2], atten[1], atten[0]];
                        for (c, f) in five.iter_mut().zip(factors) {
                            *c *= f;
                        }
                    }
                    bin += usize::from(*at(&e.spx_band_sizes, bnd)?);
                }
            }

            // noise-blended coefficient scaling from the RMS energy, the blending factors and the coordinates
            let mut bin = e.spx_src_start_freq;
            for bnd in 0..e.num_spx_bands {
                let nscale =
                    *at(at(&e.spx_noise_blend, ch)?, bnd)? * *at(&rms_energy, bnd)? * (1.0_f32 / i32::MIN as f32);
                let sscale = *at(at(&e.spx_signal_blend, ch)?, bnd)?;
                for _ in 0..usize::from(*at(&e.spx_band_sizes, bnd)?) {
                    let noise = nscale * (self.dither.get() as i32) as f32;
                    let c = at_mut(coeffs, bin)?;
                    *c *= sscale;
                    *c += noise;
                    bin += 1;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idct6_of_a_constant_is_a_dc_term() {
        // a DC input of 1<<20 gives the same value on all six outputs
        let mut v = [1 << 20, 0, 0, 0, 0, 0];
        idct6(&mut v);
        assert_eq!(v, [1 << 20; 6]);
    }
}
