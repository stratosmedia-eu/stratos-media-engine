// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Kartikey Mahendra BHATT (bhattkm at gmail dot com)
// Copyright (c) 2007-2008 Bartlomiej Wolowiec <bartek.wolowiec@gmail.com>
// Copyright (c) 2007 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) 2000, 2001 Fabrice Bellard
// Copyright (c) 2002-2004 Michael Niedermayer <michaelni@gmx.at>
// Copyright 2005 Balatoni Denes
// Copyright 2006 Loren Merritt
// Copyright (c) 2012 MIPS Technologies, Inc., California.
// Copyright (c) 2007 Bartlomiej Wolowiec <bartek.wolowiec@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported to Rust (AC-3 and the E-AC-3 branches, one core for both decoders), 2026-10-30.
// Derived from: ffmpeg/libavcodec/ac3dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3dec.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3dec_float.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3dec_fixed.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/float_dsp.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/fixed_dsp.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/fmtconvert.c @ 1041abdc962f
// The MIPS Technologies parts (libavcodec/ac3dec_fixed.c, libavutil/fixed_dsp.c) are under these terms, kept as in the
// source files (the copyright line is the MIPS line above):
//   Redistribution and use in source and binary forms, with or without
//   modification, are permitted provided that the following conditions
//   are met:
//   1. Redistributions of source code must retain the above copyright
//      notice, this list of conditions and the following disclaimer.
//   2. Redistributions in binary form must reproduce the above copyright
//      notice, this list of conditions and the following disclaimer in the
//      documentation and/or other materials provided with the distribution.
//   3. Neither the name of the MIPS Technologies, Inc., nor the names of its
//      contributors may be used to endorse or promote products derived from
//      this software without specific prior written permission.
//
//   THIS SOFTWARE IS PROVIDED BY THE MIPS TECHNOLOGIES, INC. ``AS IS'' AND
//   ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
//   IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
//   ARE DISCLAIMED.  IN NO EVENT SHALL THE MIPS TECHNOLOGIES, INC. BE LIABLE
//   FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
//   DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS
//   OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
//   HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
//   LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY
//   OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF
//   SUCH DAMAGE.
//! The AC-3 decoder (ATSC A/52, bit stream ids up to 10), float (`ac3`) and fixed-point (`ac3_fixed`) like FFmpeg's,
//! with the same options: dynamic range scale, heavy compression, dialogue normalisation target and downmix to stereo
//! or mono. E-AC-3 (AC3-03, in the `eac3` submodule and the `eac3` branches here) decodes only in the float decoder, as
//! in FFmpeg, and the fixed-point decoder refuses it with [`DecodeError::Unsupported`]; dependent frames that follow an
//! independent frame in the same packet extend its channel layout (7.1, 6.1). Enhanced coupling is refused like
//! FFmpeg does: the block fails and is concealed.
//!
//! One core serves both: everything up to the dequantised integer coefficients is shared, as in FFmpeg, and a
//! [`Backend`] does the scaling, the inverse transform with windowing and the downmix in `f32` or in 31-bit fixed
//! point with `i16` output. A damaged block is concealed with the previous block's output like FFmpeg's decoder.

mod eac3;

use self::eac3::HeaderStop;
use super::Ac3Error;
use super::bit_alloc::{BitAllocParameters, DeltaAllocation, calc_mask, calc_psd};
use super::bits::BitReader;
use super::dec_data::{
    DEFAULT_COEFFS, HEBAP_TAB, QUANTIZATION_TAB, bap1_mantissas, bap2_mantissas, bap3_mantissa, bap4_mantissas,
    bap5_mantissa, ungroup_3_in_7_bits,
};
use super::defs::{
    AC3_BLOCK_SIZE, AC3_MAX_CHANNELS, AC3_MAX_COEFS, AC3_MAX_CPL_BANDS, CPL_CH, ChannelMode, DeltaStrategy,
    EAC3_MAX_CHANNELS, EXP_D45, EXP_REUSE, Eac3FrameType,
};
use super::dsp::{Downmixer, bit_alloc_calc_bap};
use super::header::{self, FrameHeader, HeaderError};
use super::kbd;
use super::tab::{
    BAP_TAB, DB_PER_BIT_TAB, DEC_CHANNEL_MAP, EAC3_CUSTOM_CHANNEL_MAP_LOCATIONS, EAC3_DEFAULT_CPL_BAND_STRUCT,
    FAST_DECAY_TAB, FAST_GAIN_TAB, FLOOR_TAB, GAIN_LEVELS, REMATRIX_BAND_TAB, SLOW_DECAY_TAB, SLOW_GAIN_TAB,
};
use crate::lfg::Lfg;
use crate::tx::Mdct;
use std::fmt;

/// Bit set in the output mode when the output has an LFE channel (`AC3_OUTPUT_LFEON`).
const OUTPUT_LFE_ON: u8 = 8;
/// Longest frame the decoder copies (`AC3_FRAME_BUFFER_SIZE`).
const FRAME_BUFFER_SIZE: usize = 32768;
/// Farthest a sync word may be from the start of the data for the decoder to take it (C: `i > 10` gives up).
const MAX_SYNC_OFFSET: usize = 10;
/// Samples per channel of one full frame buffer: six blocks.
const FRAME_SAMPLES: usize = AC3_BLOCK_SIZE * 6;
/// The KBD window parameter of the AC-3 transform.
const KBD_ALPHA: f32 = 5.0;
/// The dither noise offset of zero-bit mantissas, see `ac3_decode_transform_coeffs_ch`.
const DITHER_OFFSET: i32 = 5_931_008;
/// Dynamic range code 127 is the largest that is always scaled by `drc_scale`.
const MAX_DRC_SCALED_CODE: u32 = 127;
/// Coupling starts at bin `subband * 12 + 37`.
const CPL_BASE_BIN: usize = 37;
/// Most coded channels including coupling: indexes of `Chan`.
const CHANNEL_SLOTS: usize = AC3_MAX_CHANNELS;

/// Which decoder to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    /// `ac3`: 32-bit float samples.
    Float,
    /// `ac3_fixed`: 31-bit fixed point inside, 16-bit samples out.
    Fixed,
}

/// A channel layout to downmix to (the decoder option `downmix`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Downmix {
    /// One channel.
    Mono,
    /// Two channels.
    Stereo,
}

/// Decoder options (FFmpeg's AVOptions of the same names).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecoderOptions {
    /// Float or fixed-point decoder.
    pub precision: Precision,
    /// Percentage of dynamic range compression to apply, 0.0 to 6.0 (`drc_scale`, default 1.0).
    pub drc_scale: f32,
    /// Use the heavy compression words instead of the dynamic range words (`heavy_compr`).
    pub heavy_compr: bool,
    /// Target level in -dBFS, -31 to 0, 0 meaning not applied (`target_level`, float decoder only).
    pub target_level: i32,
    /// Seed the dither generator from each frame's bytes (`cons_noisegen`).
    pub cons_noisegen: bool,
    /// Downmix to this layout when the stream has more channels (`downmix`).
    pub downmix: Option<Downmix>,
}

impl Default for DecoderOptions {
    fn default() -> Self {
        Self {
            precision: Precision::Float,
            drc_scale: 1.0,
            heavy_compr: false,
            target_level: 0,
            cons_noisegen: false,
            downmix: None,
        }
    }
}

/// Why a frame could not be decoded at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// No usable frame header.
    Header(HeaderError),
    /// A valid stream the decoder does not handle yet.
    Unsupported(&'static str),
    /// An option outside its range.
    Option(&'static str),
    /// Broken internal state; a bug, reported instead of panicking.
    Internal(&'static str),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header(e) => write!(f, "frame header: {e}"),
            Self::Unsupported(what) => write!(f, "unsupported: {what}"),
            Self::Option(what) => write!(f, "invalid option: {what}"),
            Self::Internal(what) => write!(f, "internal error: {what}"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl From<Ac3Error> for DecodeError {
    fn from(e: Ac3Error) -> Self {
        Self::Internal(e.reason)
    }
}

/// Decoded audio, planar, in FFmpeg's channel order (L R C LFE Ls Rs for 5.1).
#[derive(Debug, Clone, PartialEq)]
pub enum Pcm {
    /// Samples in -1.0..1.0 from the float decoder.
    Float(Vec<Vec<f32>>),
    /// 16-bit samples from the fixed-point decoder.
    Fixed(Vec<Vec<i16>>),
}

/// One decoded frame.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedFrame {
    /// The samples.
    pub pcm: Pcm,
    /// Samples per channel (256 per block).
    pub samples_per_channel: usize,
    /// Speaker mask of the output channels (`AV_CH_*`).
    pub channel_layout: u64,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Bit rate in bits per second.
    pub bit_rate: u32,
    /// Dialogue normalisation of the first programme in dB (negative).
    pub dialog_normalization: i8,
    /// The frame was damaged (truncated, or a block failed) and parts are concealed with earlier output.
    pub damaged: bool,
    /// The mixing metadata FFmpeg's decoder attaches as `AV_FRAME_DATA_DOWNMIX_INFO`: only for a stream with more than
    /// two channels that is decoded as such.
    pub downmix: Option<DownmixInfo>,
}

/// The stereo downmix metadata of a frame (`AVDownmixInfo`, `ac3_decode_frame` in `ac3dec.c`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DownmixInfo {
    /// `dmixmod`: 0 not indicated, 1 Lt/Rt, 2 Lo/Ro, 3 Pro Logic II.
    pub preferred_downmix: u8,
    /// Centre mix level for Lo/Ro (`ff_ac3_gain_levels[cmixlev]`).
    pub center_mix_level: f32,
    /// Surround mix level for Lo/Ro (`ff_ac3_gain_levels[surmixlev]`).
    pub surround_mix_level: f32,
    /// The stream names an LFE mix level (E-AC-3 `lfemixlevcod`); otherwise the LFE is mixed at zero.
    pub lfe_mix_level_exists: bool,
}

/// Result of [`Ac3Decoder::decode`].
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    /// Bytes of the input the call used (the frame plus any bytes before its sync word).
    pub consumed: usize,
    /// The frame; `None` when the sync word was too far from the start to be taken.
    pub frame: Option<DecodedFrame>,
}

/// Where a coded channel's output goes (`outptr`).
#[derive(Debug, Clone, Copy)]
enum OutLoc {
    /// The saved last block of an output channel (`s->output[c]`), used as scratch for unmapped channels.
    Scratch(usize),
    /// The frame buffer of output channel `k` (`s->output_buffer[k]`), at the current block.
    Frame(usize),
}

/// Sample-type specific parts of the decoder.
trait Backend: Sized {
    /// Transform coefficient and delay sample type.
    type Coef: Copy + Default;
    /// Output sample type.
    type Out: Copy + Default;
    /// Dynamic range gain type.
    type Gain: Copy + Default;
    /// Downmix matrix entry type.
    type Matrix: Copy + Default;

    /// The decoder has an E-AC-3 mode (FFmpeg registers `eac3` only for the float decoder).
    const HAS_EAC3: bool;

    fn new(opts: &DecoderOptions) -> Result<Self, DecodeError>;
    /// The coefficients as `f32` for spectral extension, `None` for the fixed-point decoder.
    fn spx_view(coefs: &mut [Self::Coef]) -> Option<&mut [f32]>;
    fn unity_gain() -> Self::Gain;
    fn range(&self, code: u32) -> Self::Gain;
    fn scale_range(&self, range: Self::Gain) -> Self::Gain;
    fn heavy_range(&self, code: u32) -> Self::Gain;
    fn scale_coefs(&self, dst: &mut [Self::Coef], src: &[i32], gain: Self::Gain, level_gain: f32);
    fn imdct(
        &mut self,
        coefs: &[Self::Coef],
        switched: bool,
        delay: &mut [Self::Coef],
        out: &mut [Self::Out],
    ) -> Result<(), Ac3Error>;
    fn matrix(value: f32) -> Self::Matrix;
    fn downmix_coefs(
        &mut self,
        planes: &mut [&mut [Self::Coef]],
        matrix: &[&[Self::Matrix]],
        out_ch: usize,
        in_ch: usize,
        len: usize,
    ) -> Result<(), Ac3Error>;
    fn downmix_out(
        &mut self,
        planes: &mut [&mut [Self::Out]],
        matrix: &[&[Self::Matrix]],
        out_ch: usize,
        in_ch: usize,
        len: usize,
    ) -> Result<(), Ac3Error>;
    fn pcm(planes: Vec<Vec<Self::Out>>) -> Pcm;
}

const INTERNAL: Ac3Error = Ac3Error::new("decoder state out of range");

/// `vector_fmul_window` of `float_dsp.c`: overlap-add of `src0` (the delay) and `src1` through the window.
fn fmul_window_float(dst: &mut [f32], src0: &[f32], src1: &[f32], win: &[f32], len: usize) -> Result<(), Ac3Error> {
    for p in 0..len {
        let (i, j) = (p, len - 1 - p);
        let s0 = *src0.get(p).ok_or(INTERNAL)?;
        let s1 = *src1.get(j).ok_or(INTERNAL)?;
        let wi = *win.get(p).ok_or(INTERNAL)?;
        let wj = *win.get(len + j).ok_or(INTERNAL)?;
        *dst.get_mut(i).ok_or(INTERNAL)? = s0 * wj - s1 * wi;
        *dst.get_mut(len + j).ok_or(INTERNAL)? = s0 * wi + s1 * wj;
    }
    Ok(())
}

/// `vector_fmul_window_scaled` of `libavutil/fixed_dsp.c` with `bits` = 8: windowing in 31-bit fixed point, rounded to 16 bits.
fn fmul_window_fixed(dst: &mut [i16], src0: &[i32], src1: &[i32], win: &[i32], len: usize) -> Result<(), Ac3Error> {
    const BITS: u32 = 8;
    let round = 1_i64 << (BITS - 1);
    let clip = |v: i64| i16::try_from(v.clamp(i64::from(i16::MIN), i64::from(i16::MAX))).unwrap_or(0);
    for p in 0..len {
        let (i, j) = (p, len - 1 - p);
        let s0 = i64::from(*src0.get(p).ok_or(INTERNAL)?);
        let s1 = i64::from(*src1.get(j).ok_or(INTERNAL)?);
        let wi = i64::from(*win.get(p).ok_or(INTERNAL)?);
        let wj = i64::from(*win.get(len + j).ok_or(INTERNAL)?);
        *dst.get_mut(i).ok_or(INTERNAL)? = clip((((s0 * wj - s1 * wi + 0x4000_0000) >> 31) + round) >> BITS);
        *dst.get_mut(len + j).ok_or(INTERNAL)? = clip((((s0 * wi + s1 * wj + 0x4000_0000) >> 31) + round) >> BITS);
    }
    Ok(())
}

/// The float decoder's parts.
struct FloatBackend {
    window: Vec<f32>,
    tx128: Mdct<f32>,
    tx256: Mdct<f32>,
    downmixer: Downmixer,
    dynamic_range_tab: Vec<f32>,
    heavy_range_tab: Vec<f32>,
    drc_scale: f32,
    target_level: i32,
}

impl Backend for FloatBackend {
    type Coef = f32;
    type Out = f32;
    type Gain = f32;
    type Matrix = f32;

    const HAS_EAC3: bool = true;

    fn spx_view(coefs: &mut [f32]) -> Option<&mut [f32]> {
        Some(coefs)
    }

    fn new(opts: &DecoderOptions) -> Result<Self, DecodeError> {
        let tx = |n| Mdct::<f32>::new(n, true, 1.0).map_err(|_| DecodeError::Internal("transform"));
        // dynamic range table (A/52 section 7.7.1) and heavy compression table (7.7.2)
        let dynamic_range_tab = (0..256_i32)
            .map(|i| {
                let v = (i >> 5) - ((i >> 7) << 3) - 5;
                2.0_f32.powi(v) * ((i & 0x1F) | 0x20) as f32
            })
            .collect();
        let heavy_range_tab = (0..256_i32)
            .map(|i| {
                let v = (i >> 4) - ((i >> 7) << 4) - 4;
                2.0_f32.powi(v) * ((i & 0xF) | 0x10) as f32
            })
            .collect();
        Ok(Self {
            window: kbd::window_float(KBD_ALPHA, AC3_BLOCK_SIZE),
            tx128: tx(128)?,
            tx256: tx(256)?,
            downmixer: Downmixer::new(),
            dynamic_range_tab,
            heavy_range_tab,
            drc_scale: opts.drc_scale,
            target_level: opts.target_level,
        })
    }

    fn unity_gain() -> f32 {
        1.0
    }

    fn range(&self, code: u32) -> f32 {
        usize::try_from(code)
            .ok()
            .and_then(|i| self.dynamic_range_tab.get(i))
            .copied()
            .unwrap_or(1.0)
    }

    fn scale_range(&self, range: f32) -> f32 {
        range.powf(self.drc_scale)
    }

    fn heavy_range(&self, code: u32) -> f32 {
        usize::try_from(code)
            .ok()
            .and_then(|i| self.heavy_range_tab.get(i))
            .copied()
            .unwrap_or(1.0)
    }

    fn scale_coefs(&self, dst: &mut [f32], src: &[i32], gain: f32, level_gain: f32) {
        let mut gain = gain;
        if self.target_level != 0 {
            gain *= level_gain;
        }
        gain *= 1.0 / 4_194_304.0_f32;
        for (d, &s) in dst.iter_mut().zip(src) {
            *d = s as f32 * gain;
        }
    }

    fn imdct(&mut self, coefs: &[f32], switched: bool, delay: &mut [f32], out: &mut [f32]) -> Result<(), Ac3Error> {
        let mut tmp = [0.0_f32; AC3_BLOCK_SIZE];
        let half = AC3_BLOCK_SIZE / 2;
        if switched {
            let mut x = [0.0_f32; AC3_BLOCK_SIZE / 2];
            let mut low = [0.0_f32; AC3_BLOCK_SIZE / 2];
            for (i, v) in x.iter_mut().enumerate() {
                *v = *coefs.get(2 * i).ok_or(INTERNAL)?;
            }
            self.tx128.transform(&mut low, &x).map_err(|_| INTERNAL)?;
            fmul_window_float(out, delay, &low, &self.window, half)?;
            for (i, v) in x.iter_mut().enumerate() {
                *v = *coefs.get(2 * i + 1).ok_or(INTERNAL)?;
            }
            let d = delay.get_mut(..half).ok_or(INTERNAL)?;
            self.tx128.transform(d, &x).map_err(|_| INTERNAL)?;
        } else {
            self.tx256.transform(&mut tmp, coefs).map_err(|_| INTERNAL)?;
            fmul_window_float(out, delay, &tmp, &self.window, half)?;
            let (d, t) = (delay.get_mut(..half).ok_or(INTERNAL)?, tmp.get(half..).ok_or(INTERNAL)?);
            d.copy_from_slice(t);
        }
        Ok(())
    }

    fn matrix(value: f32) -> f32 {
        value
    }

    fn downmix_coefs(
        &mut self,
        planes: &mut [&mut [f32]],
        matrix: &[&[f32]],
        out_ch: usize,
        in_ch: usize,
        len: usize,
    ) -> Result<(), Ac3Error> {
        self.downmixer.downmix(planes, matrix, out_ch, in_ch, len)
    }

    fn downmix_out(
        &mut self,
        planes: &mut [&mut [f32]],
        matrix: &[&[f32]],
        out_ch: usize,
        in_ch: usize,
        len: usize,
    ) -> Result<(), Ac3Error> {
        self.downmixer.downmix(planes, matrix, out_ch, in_ch, len)
    }

    fn pcm(planes: Vec<Vec<f32>>) -> Pcm {
        Pcm::Float(planes)
    }
}

/// The fixed-point decoder's parts.
struct FixedBackend {
    window: Vec<i32>,
    tx128: Mdct<i32>,
    tx256: Mdct<i32>,
    downmixer: Downmixer,
}

impl Backend for FixedBackend {
    type Coef = i32;
    type Out = i16;
    type Gain = i32;
    type Matrix = i16;

    const HAS_EAC3: bool = false;

    fn spx_view(_coefs: &mut [i32]) -> Option<&mut [f32]> {
        None
    }

    fn new(_opts: &DecoderOptions) -> Result<Self, DecodeError> {
        let tx = |n| Mdct::<i32>::new(n, true, 1.0).map_err(|_| DecodeError::Internal("transform"));
        Ok(Self {
            window: kbd::window_fixed(KBD_ALPHA, AC3_BLOCK_SIZE),
            tx128: tx(128)?,
            tx256: tx(256)?,
            downmixer: Downmixer::new(),
        })
    }

    fn unity_gain() -> i32 {
        0
    }

    /// `AC3_RANGE(x)`: `x | ((x & 128) << 1)`, a 9-bit two's complement pattern.
    fn range(&self, code: u32) -> i32 {
        i32::try_from(code | ((code & 128) << 1)).unwrap_or(0)
    }

    /// `AC3_DYNAMIC_RANGE(x)` is the identity in the fixed-point decoder.
    fn scale_range(&self, range: i32) -> i32 {
        range
    }

    /// `AC3_HEAVY_RANGE(x)`: `x << 1`.
    fn heavy_range(&self, code: u32) -> i32 {
        i32::try_from(code << 1).unwrap_or(0)
    }

    /// `scale_coefs` of `ac3dec_fixed.c`: multiplies by `(dynrng & 0x1f) + 0x20` and shifts by `4 - (dynrng >> 5)` with
    /// the 9-bit sign extension; all arithmetic is 32-bit wrapping like the C `int`.
    fn scale_coefs(&self, dst: &mut [i32], src: &[i32], dynrng: i32, _level_gain: f32) {
        let mut mul = (dynrng & 0x1f) as u32 + 0x20;
        // sign_extend(dynrng, 9) >> 5
        let extended = ((dynrng as u32) << 23) as i32 >> 23;
        let mut shift = 4 - (extended >> 5);
        if shift > 0 {
            let round = 1_i32 << (shift - 1);
            let shift = shift as u32;
            for (d, &s) in dst.iter_mut().zip(src) {
                *d = s.wrapping_mul(mul as i32).wrapping_add(round) >> shift.min(31);
            }
        } else {
            shift = -shift;
            mul <<= (shift as u32).min(31);
            for (d, &s) in dst.iter_mut().zip(src) {
                *d = s.wrapping_mul(mul as i32);
            }
        }
    }

    fn imdct(&mut self, coefs: &[i32], switched: bool, delay: &mut [i32], out: &mut [i16]) -> Result<(), Ac3Error> {
        let mut tmp = [0_i32; AC3_BLOCK_SIZE];
        let half = AC3_BLOCK_SIZE / 2;
        if switched {
            let mut x = [0_i32; AC3_BLOCK_SIZE / 2];
            let mut low = [0_i32; AC3_BLOCK_SIZE / 2];
            for (i, v) in x.iter_mut().enumerate() {
                *v = *coefs.get(2 * i).ok_or(INTERNAL)?;
            }
            self.tx128.transform(&mut low, &x).map_err(|_| INTERNAL)?;
            fmul_window_fixed(out, delay, &low, &self.window, half)?;
            for (i, v) in x.iter_mut().enumerate() {
                *v = *coefs.get(2 * i + 1).ok_or(INTERNAL)?;
            }
            let d = delay.get_mut(..half).ok_or(INTERNAL)?;
            self.tx128.transform(d, &x).map_err(|_| INTERNAL)?;
        } else {
            self.tx256.transform(&mut tmp, coefs).map_err(|_| INTERNAL)?;
            fmul_window_fixed(out, delay, &tmp, &self.window, half)?;
            let (d, t) = (delay.get_mut(..half).ok_or(INTERNAL)?, tmp.get(half..).ok_or(INTERNAL)?);
            d.copy_from_slice(t);
        }
        Ok(())
    }

    /// `FIXR12(x)`: `(int)(x * 4096 + 0.5)`, stored in 16 bits.
    fn matrix(value: f32) -> i16 {
        ((f64::from(value * 4096.0) + 0.5) as i32) as i16
    }

    fn downmix_coefs(
        &mut self,
        planes: &mut [&mut [i32]],
        matrix: &[&[i16]],
        out_ch: usize,
        in_ch: usize,
        len: usize,
    ) -> Result<(), Ac3Error> {
        self.downmixer.downmix_fixed(planes, matrix, out_ch, in_ch, len)
    }

    /// `ac3_downmix_c_fixed16` of `ac3dec_fixed.c`: the same on 16-bit samples with 32-bit sums.
    fn downmix_out(
        &mut self,
        planes: &mut [&mut [i16]],
        matrix: &[&[i16]],
        out_ch: usize,
        in_ch: usize,
        len: usize,
    ) -> Result<(), Ac3Error> {
        if !(1..=2).contains(&out_ch) || in_ch == 0 || in_ch > planes.len() || matrix.len() < out_ch {
            return Err(INTERNAL);
        }
        let m = |row: usize, col: usize| matrix.get(row).and_then(|r| r.get(col)).copied().map_or(0, i32::from);
        for i in 0..len {
            let (mut v0, mut v1) = (0_i32, 0_i32);
            for (j, plane) in planes.iter().take(in_ch).enumerate() {
                let s = i32::from(*plane.get(i).ok_or(INTERNAL)?);
                v0 = v0.wrapping_add(s.wrapping_mul(m(0, j)));
                v1 = v1.wrapping_add(s.wrapping_mul(m(1, j)));
            }
            let narrow = |v: i32| (v.wrapping_add(2048) >> 12) as i16;
            *planes.first_mut().and_then(|p| p.get_mut(i)).ok_or(INTERNAL)? = narrow(v0);
            if out_ch == 2 {
                *planes.get_mut(1).and_then(|p| p.get_mut(i)).ok_or(INTERNAL)? = narrow(v1);
            }
        }
        Ok(())
    }

    fn pcm(planes: Vec<Vec<i16>>) -> Pcm {
        Pcm::Fixed(planes)
    }
}

/// Per-channel decoder state. Index 0 of the channel array is the coupling channel, 1.. the full-bandwidth channels
/// in coded order, then the LFE channel.
#[derive(Clone)]
struct Chan {
    start_freq: usize,
    end_freq: usize,
    num_exp_groups: usize,
    dexps: [i8; AC3_MAX_COEFS],
    bap: [u8; AC3_MAX_COEFS],
    psd: [i16; AC3_MAX_COEFS],
    band_psd: [i16; 50],
    mask: [i16; 50],
    snr_offset: i32,
    fast_gain: i32,
    dba_mode: DeltaStrategy,
    dba_nsegs: usize,
    dba_offsets: [u8; 8],
    dba_lengths: [u8; 8],
    dba_values: [u8; 8],
    dither: bool,
    block_switch: bool,
    in_cpl: bool,
    first_cpl_coords: bool,
    cpl_coords: [i32; AC3_MAX_CPL_BANDS],
    /// Dequantised mantissas shifted by their exponents (`fixed_coeffs`).
    fixed: [i32; AC3_MAX_COEFS],
}

impl Chan {
    fn new() -> Self {
        Self {
            start_freq: 0,
            end_freq: 0,
            num_exp_groups: 0,
            dexps: [0; AC3_MAX_COEFS],
            bap: [0; AC3_MAX_COEFS],
            psd: [0; AC3_MAX_COEFS],
            band_psd: [0; 50],
            mask: [0; 50],
            snr_offset: 0,
            fast_gain: 0,
            dba_mode: DeltaStrategy::Reuse,
            dba_nsegs: 0,
            dba_offsets: [0; 8],
            dba_lengths: [0; 8],
            dba_values: [0; 8],
            dither: false,
            block_switch: false,
            in_cpl: false,
            first_cpl_coords: false,
            cpl_coords: [0; AC3_MAX_CPL_BANDS],
            fixed: [0; AC3_MAX_COEFS],
        }
    }
}

/// Grouped mantissas for 3-level, 5-level and 11-level quantisation (`mant_groups`).
#[derive(Default)]
struct MantGroups {
    b1_mant: [i32; 2],
    b2_mant: [i32; 2],
    b4_mant: i32,
    b1: usize,
    b2: usize,
    b4: usize,
}

fn at<T>(slice: &[T], index: usize) -> Result<&T, Ac3Error> {
    slice.get(index).ok_or(INTERNAL)
}

fn at_mut<T>(slice: &mut [T], index: usize) -> Result<&mut T, Ac3Error> {
    slice.get_mut(index).ok_or(INTERNAL)
}

/// Decodes the grouped exponents of one channel (`decode_exponents`, A/52 section 7.1.3).
fn decode_exponents(
    gbc: &mut BitReader<'_>,
    exp_strategy: u8,
    ngrps: usize,
    absexp: i32,
    dexps: &mut [i8],
) -> Result<(), Ac3Error> {
    const BAD_GROUP: Ac3Error = Ac3Error::new("exponent group out of range");
    let mut dexp = [0_u8; AC3_MAX_COEFS + 3];
    let group_size = usize::from(exp_strategy) + usize::from(exp_strategy == EXP_D45);
    // unpack groups
    for grp in 0..ngrps {
        let expacc = gbc.get(7)?;
        if expacc >= 125 {
            return Err(BAD_GROUP);
        }
        let unpacked = ungroup_3_in_7_bits(expacc as usize).ok_or(BAD_GROUP)?;
        for (k, &v) in unpacked.iter().enumerate() {
            *at_mut(&mut dexp, grp * 3 + k)? = v;
        }
    }
    // convert to absolute exps and expand groups
    let mut prevexp = absexp;
    let mut j = 0;
    for &d in dexp.iter().take(ngrps * 3) {
        prevexp += i32::from(d) - 2;
        if !(0..=24).contains(&prevexp) {
            return Err(BAD_GROUP);
        }
        for _ in 0..group_size {
            *at_mut(dexps, j)? = prevexp as i8;
            j += 1;
        }
    }
    Ok(())
}

/// Reads the band structure of the coupling or spectral extension range and returns the number of bands and their
/// sizes in bins (`decode_band_structure`, without enhanced coupling). `band_struct` is reset to `default` in block 0.
fn decode_band_structure(
    gbc: &mut BitReader<'_>,
    blk: usize,
    eac3: bool,
    start_subband: usize,
    end_subband: usize,
    default: &[u8],
    band_struct: &mut [u8],
) -> Result<(usize, [u8; 22]), Ac3Error> {
    let n_subbands = end_subband.checked_sub(start_subband).ok_or(INTERNAL)?;
    if blk == 0 {
        for (dst, &src) in band_struct.iter_mut().zip(default) {
            *dst = src;
        }
    }
    let base = start_subband + 1;
    // decode the band structure from the bit stream or use the default
    if !eac3 || gbc.flag()? {
        for subbnd in 0..n_subbands.saturating_sub(1) {
            *at_mut(band_struct, base + subbnd)? = u8::from(gbc.flag()?);
        }
    }
    // number of bands and band sizes
    let mut n_bands = n_subbands;
    let mut sizes = [0_u8; 22];
    *at_mut(&mut sizes, 0)? = 12;
    let mut bnd = 0;
    for subbnd in 1..n_subbands {
        if *at(band_struct, base + subbnd - 1)? != 0 {
            n_bands -= 1;
            *at_mut(&mut sizes, bnd)? += 12;
        } else {
            bnd += 1;
            *at_mut(&mut sizes, bnd)? = 12;
        }
    }
    Ok((n_bands, sizes))
}

/// Decoder core for one sample backend.
struct Core<B: Backend> {
    opts: DecoderOptions,
    backend: B,
    dither: Lfg,
    chans: Vec<Chan>,
    coef: Vec<[B::Coef; AC3_MAX_COEFS]>,
    delay: Vec<[B::Coef; AC3_BLOCK_SIZE]>,
    /// The last block of each output channel (`s->output`).
    output: Vec<[B::Out; AC3_BLOCK_SIZE]>,
    /// The frame's output per output channel (`s->output_buffer`).
    output_buffer: Vec<Vec<B::Out>>,
    outptr: [OutLoc; CHANNEL_SLOTS],
    downmix_coeffs: [[B::Matrix; CHANNEL_SLOTS]; 2],
    // header-derived
    hdr: Option<FrameHeader>,
    channels: usize,
    fbw_channels: usize,
    lfe_ch: usize,
    lfe_on: bool,
    channel_mode: u8,
    output_mode: u8,
    out_channels: usize,
    num_blocks: usize,
    center_mix_level: usize,
    surround_mix_level: usize,
    dialog_normalization: [i32; 2],
    compression_exists: [bool; 2],
    heavy_dynamic_range: [B::Gain; 2],
    level_gain: [f32; 2],
    // state kept between blocks and frames
    dynamic_range: [B::Gain; 2],
    downmixed: bool,
    bit_alloc_params: BitAllocParameters,
    first_cpl_leak: bool,
    cpl_in_use: [bool; 6],
    phase_flags_in_use: bool,
    phase_flags: [bool; AC3_MAX_CPL_BANDS],
    num_cpl_bands: usize,
    cpl_band_struct: [u8; AC3_MAX_CPL_BANDS],
    cpl_band_sizes: [u8; AC3_MAX_CPL_BANDS],
    num_rematrixing_bands: usize,
    rematrixing_flags: [bool; 4],
    exp_strategy: [[u8; CHANNEL_SLOTS]; 6],
    /// E-AC-3 syntax state.
    e: eac3::State,
    /// Sample rate of the current frame.
    sample_rate: u32,
    /// Bit rate of the current frame.
    bit_rate: u32,
    /// Frame size of the current frame in bytes.
    frame_size: usize,
    /// Bytes of all frames of the packet so far (`superframe_size`).
    superframe_size: usize,
    /// Output mode and bit rate of the independent frame that a dependent frame extends.
    prev_output_mode: u8,
    prev_bit_rate: u32,
}

impl<B: Backend> Core<B> {
    fn new(opts: DecoderOptions) -> Result<Self, DecodeError> {
        let backend = B::new(&opts)?;
        let unity = B::unity_gain();
        Ok(Self {
            dither: Lfg::new(0),
            chans: vec![Chan::new(); CHANNEL_SLOTS],
            coef: vec![[B::Coef::default(); AC3_MAX_COEFS]; CHANNEL_SLOTS],
            delay: vec![[B::Coef::default(); AC3_BLOCK_SIZE]; EAC3_MAX_CHANNELS],
            output: vec![[B::Out::default(); AC3_BLOCK_SIZE]; EAC3_MAX_CHANNELS],
            output_buffer: vec![vec![B::Out::default(); FRAME_SAMPLES]; EAC3_MAX_CHANNELS],
            outptr: [OutLoc::Scratch(0); CHANNEL_SLOTS],
            downmix_coeffs: [[B::Matrix::default(); CHANNEL_SLOTS]; 2],
            hdr: None,
            channels: 0,
            fbw_channels: 0,
            lfe_ch: 0,
            lfe_on: false,
            channel_mode: 0,
            output_mode: 0,
            out_channels: 0,
            num_blocks: 6,
            center_mix_level: 5,
            surround_mix_level: 6,
            dialog_normalization: [0; 2],
            compression_exists: [false; 2],
            heavy_dynamic_range: [unity; 2],
            level_gain: [1.0; 2],
            dynamic_range: [unity; 2],
            downmixed: true,
            bit_alloc_params: BitAllocParameters::default(),
            first_cpl_leak: false,
            cpl_in_use: [false; 6],
            phase_flags_in_use: false,
            phase_flags: [false; AC3_MAX_CPL_BANDS],
            num_cpl_bands: 0,
            cpl_band_struct: [0; AC3_MAX_CPL_BANDS],
            cpl_band_sizes: [0; AC3_MAX_CPL_BANDS],
            num_rematrixing_bands: 0,
            rematrixing_flags: [false; 4],
            exp_strategy: [[0; CHANNEL_SLOTS]; 6],
            e: eac3::State::new(),
            sample_rate: 0,
            bit_rate: 0,
            frame_size: 0,
            superframe_size: 0,
            prev_output_mode: 0,
            prev_bit_rate: 0,
            backend,
            opts,
        })
    }

    /// `ac3_decode_flush`: forgets everything about earlier frames.
    fn flush(&mut self) -> Result<(), DecodeError> {
        *self = Self::new(self.opts)?;
        Ok(())
    }

    /// Takes the header fields into the decoder state (the AC-3 part of `parse_frame_header`).
    fn apply_header(&mut self, hdr: &FrameHeader) -> Result<(), Ac3Error> {
        self.bit_alloc_params.sr_code = usize::from(hdr.sr_code);
        self.bit_alloc_params.sr_shift = usize::from(hdr.sr_shift);
        self.channel_mode = hdr.channel_mode;
        self.lfe_on = hdr.lfe_on;
        self.channels = usize::from(hdr.channels);
        self.fbw_channels = self.channels - usize::from(hdr.lfe_on);
        self.lfe_ch = self.fbw_channels + 1;
        self.num_blocks = usize::from(hdr.num_blocks);
        self.center_mix_level = usize::from(hdr.center_mix_level);
        self.surround_mix_level = usize::from(hdr.surround_mix_level);
        if self.lfe_on {
            let lfe = at_mut(&mut self.chans, self.lfe_ch)?;
            lfe.start_freq = 0;
            lfe.end_freq = 7;
            lfe.num_exp_groups = 2;
            lfe.in_cpl = false;
        }
        self.sample_rate = hdr.sample_rate;
        self.bit_rate = hdr.bit_rate;
        self.frame_size = usize::from(hdr.frame_size);
        self.e.frame_type = hdr.frame_type;
        if hdr.bitstream_id <= 10 {
            self.e.set_ac3_syntax();
            self.first_cpl_leak = false;
        } else {
            self.e.eac3 = true;
        }
        // volume control params
        for i in 0..if self.channel_mode != 0 { 1 } else { 2 } {
            let mut dialnorm = i32::from(*at(&hdr.dialog_normalization, i)?);
            if dialnorm == 0 {
                dialnorm = -31;
            }
            *at_mut(&mut self.dialog_normalization, i)? = dialnorm;
            if self.opts.target_level != 0 {
                *at_mut(&mut self.level_gain, i)? = 2.0_f32.powf((self.opts.target_level - dialnorm) as f32 / 6.0);
            }
            let exists = *at(&hdr.compression_exists, i)?;
            // FFmpeg's E-AC-3 header code does not record that the compression word exists
            if !self.e.eac3 {
                *at_mut(&mut self.compression_exists, i)? = exists;
            }
            if exists {
                *at_mut(&mut self.heavy_dynamic_range, i)? =
                    self.backend.heavy_range(u32::from(*at(&hdr.heavy_dynamic_range, i)?));
            }
        }
        Ok(())
    }

    /// Stereo (or mono) downmix coefficients from the header (`set_downmix_coeffs`, A/52 section 7.8.2).
    fn set_downmix_coeffs(&mut self) -> Result<(), Ac3Error> {
        let cmix = *at(&GAIN_LEVELS, self.center_mix_level)?;
        let smix = *at(&GAIN_LEVELS, self.surround_mix_level)?;
        let mode = usize::from(self.channel_mode);
        let mut c = [[0.0_f32; CHANNEL_SLOTS]; 2];
        for i in 0..self.fbw_channels {
            let default = at(at(&DEFAULT_COEFFS, mode)?, i)?;
            *at_mut(at_mut(&mut c, 0)?, i)? = *at(&GAIN_LEVELS, usize::from(*at(default, 0)?))?;
            *at_mut(at_mut(&mut c, 1)?, i)? = *at(&GAIN_LEVELS, usize::from(*at(default, 1)?))?;
        }
        let minus3db = |v: f32| (f64::from(v) * std::f64::consts::FRAC_1_SQRT_2) as f32;
        let set_both = |c: &mut [[f32; CHANNEL_SLOTS]; 2], idx: usize, v: f32| -> Result<(), Ac3Error> {
            *at_mut(at_mut(c, 0)?, idx)? = v;
            *at_mut(at_mut(c, 1)?, idx)? = v;
            Ok(())
        };
        if mode > 1 && mode & 1 != 0 {
            set_both(&mut c, 1, cmix)?;
        }
        if mode == 4 || mode == 5 {
            set_both(&mut c, mode - 2, minus3db(smix))?;
        }
        if mode == 6 || mode == 7 {
            let nf = mode - 4;
            *at_mut(at_mut(&mut c, 0)?, nf)? = smix;
            *at_mut(at_mut(&mut c, 1)?, nf + 1)? = smix;
        }
        // renormalize
        let (mut norm0, mut norm1) = (0.0_f32, 0.0_f32);
        for i in 0..self.fbw_channels {
            norm0 += *at(at(&c, 0)?, i)?;
            norm1 += *at(at(&c, 1)?, i)?;
        }
        norm0 = 1.0 / norm0;
        norm1 = 1.0 / norm1;
        for i in 0..self.fbw_channels {
            *at_mut(at_mut(&mut c, 0)?, i)? *= norm0;
            *at_mut(at_mut(&mut c, 1)?, i)? *= norm1;
        }
        if self.output_mode == ChannelMode::Mono.code() {
            for i in 0..self.fbw_channels {
                let sum = *at(at(&c, 0)?, i)? + *at(at(&c, 1)?, i)?;
                *at_mut(at_mut(&mut c, 0)?, i)? = minus3db(sum);
            }
        }
        for i in 0..self.fbw_channels {
            *at_mut(at_mut(&mut self.downmix_coeffs, 0)?, i)? = B::matrix(*at(at(&c, 0)?, i)?);
            *at_mut(at_mut(&mut self.downmix_coeffs, 1)?, i)? = B::matrix(*at(at(&c, 1)?, i)?);
        }
        Ok(())
    }
}

impl<B: Backend> Core<B> {
    /// Decodes the mantissas of one channel (`ac3_decode_transform_coeffs_ch`, A/52 section 7.3).
    fn decode_transform_coeffs_ch(
        &mut self,
        gbc: &mut BitReader<'_>,
        ch: usize,
        m: &mut MantGroups,
    ) -> Result<(), Ac3Error> {
        let chan = at_mut(&mut self.chans, ch)?;
        let dither_on = ch == CPL_CH || chan.dither;
        let (start, end) = (chan.start_freq, chan.end_freq);
        let baps = chan.bap.get(start..end).ok_or(INTERNAL)?;
        let exps = chan.dexps.get(start..end).ok_or(INTERNAL)?;
        let coeffs = chan.fixed.get_mut(start..end).ok_or(INTERNAL)?;
        for ((coeff, &bap), &exp) in coeffs.iter_mut().zip(baps).zip(exps) {
            let mantissa: i32 = match bap {
                0 => {
                    // random noise with approximate range of -0.707 to 0.707
                    if dither_on {
                        ((((self.dither.get() >> 8) * 181) >> 8) as i32) - DITHER_OFFSET
                    } else {
                        0
                    }
                }
                1 => {
                    if m.b1 > 0 {
                        m.b1 -= 1;
                        *at(&m.b1_mant, m.b1)?
                    } else {
                        let bits = gbc.get(5)? as usize;
                        let row = &bap1_mantissas(bits).ok_or(INTERNAL)?;
                        m.b1_mant = [*at(row, 2)?, *at(row, 1)?];
                        m.b1 = 2;
                        *at(row, 0)?
                    }
                }
                2 => {
                    if m.b2 > 0 {
                        m.b2 -= 1;
                        *at(&m.b2_mant, m.b2)?
                    } else {
                        let bits = gbc.get(7)? as usize;
                        let row = &bap2_mantissas(bits).ok_or(INTERNAL)?;
                        m.b2_mant = [*at(row, 2)?, *at(row, 1)?];
                        m.b2 = 2;
                        *at(row, 0)?
                    }
                }
                3 => bap3_mantissa(gbc.get(3)? as usize),
                4 => {
                    if m.b4 > 0 {
                        m.b4 = 0;
                        m.b4_mant
                    } else {
                        let bits = gbc.get(7)? as usize;
                        let row = &bap4_mantissas(bits).ok_or(INTERNAL)?;
                        m.b4_mant = *at(row, 1)?;
                        m.b4 = 1;
                        *at(row, 0)?
                    }
                }
                5 => bap5_mantissa(gbc.get(4)? as usize),
                _ => {
                    // 6 to 15: shift the mantissa and sign-extend it; a bap above 15 does not occur in plain AC-3
                    let bap = usize::from(bap.min(15));
                    let bits = u32::from(*at(&QUANTIZATION_TAB, bap)?);
                    ((gbc.get_signed(bits)? as u32) << (24 - bits)) as i32
                }
            };
            // `mantissa >> exps[freq]`; an exponent of 31 or more cannot occur (at most 30)
            *coeff = mantissa >> u32::try_from(exp).unwrap_or(0).min(31);
        }
        Ok(())
    }

    /// Generates the coefficients of the coupled channels from the coupling channel (`calc_transform_coeffs_cpl`).
    fn calc_transform_coeffs_cpl(&mut self) -> Result<(), Ac3Error> {
        let (cpl, rest) = self.chans.split_first_mut().ok_or(INTERNAL)?;
        let mut bin = cpl.start_freq;
        for band in 0..self.num_cpl_bands {
            let band_start = bin;
            let band_end = bin + usize::from(*at(&self.cpl_band_sizes, band)?);
            for (idx, chan) in rest.iter_mut().enumerate().take(self.fbw_channels) {
                let ch = idx + 1;
                if !chan.in_cpl {
                    continue;
                }
                let coord = i64::from(*at(&chan.cpl_coords, band)? << 5);
                for b in band_start..band_end {
                    let src = i64::from(*at(&cpl.fixed, b)?) * 16;
                    // MULH: the high 32 bits of the 64-bit product
                    *at_mut(&mut chan.fixed, b)? = ((i64::from(src as i32) * coord) >> 32) as i32;
                }
                if ch == 2 && *at(&self.phase_flags, band)? {
                    for b in band_start..band_end {
                        let v = at_mut(&mut chan.fixed, b)?;
                        *v = v.wrapping_neg();
                    }
                }
            }
            bin = band_end;
        }
        Ok(())
    }

    /// Decodes the mantissas of a channel that uses AHT: all six blocks are coded in the first block of the frame
    /// (`decode_transform_coeffs_ch`).
    fn decode_transform_coeffs_ch_any(
        &mut self,
        gbc: &mut BitReader<'_>,
        blk: usize,
        ch: usize,
        m: &mut MantGroups,
    ) -> Result<(), Ac3Error> {
        if !*at(&self.e.channel_uses_aht, ch)? {
            return self.decode_transform_coeffs_ch(gbc, ch, m);
        }
        if blk == 0 {
            self.decode_aht_ch(gbc, ch)?;
        }
        let chan = at_mut(&mut self.chans, ch)?;
        let pre = at(&self.e.pre_mantissa, ch)?;
        for bin in chan.start_freq..chan.end_freq {
            let mantissa = *at(at(pre, bin)?, blk)?;
            let shift = u32::try_from(*at(&chan.dexps, bin)?).unwrap_or(0).min(31);
            *at_mut(&mut chan.fixed, bin)? = mantissa >> shift;
        }
        Ok(())
    }

    /// Decodes the transform coefficients of a block (`decode_transform_coeffs`).
    fn decode_transform_coeffs(&mut self, gbc: &mut BitReader<'_>, blk: usize) -> Result<(), Ac3Error> {
        let mut m = MantGroups::default();
        let mut got_cplchan = false;
        for ch in 1..=self.channels {
            // transform coefficients for full-bandwidth channel
            self.decode_transform_coeffs_ch_any(gbc, blk, ch, &mut m)?;
            // transform coefficients for coupling channel come right after the coefficients of the first coupled
            // channel
            let end = if at(&self.chans, ch)?.in_cpl {
                if !got_cplchan {
                    self.decode_transform_coeffs_ch_any(gbc, blk, CPL_CH, &mut m)?;
                    self.calc_transform_coeffs_cpl()?;
                    got_cplchan = true;
                }
                at(&self.chans, CPL_CH)?.end_freq
            } else {
                at(&self.chans, ch)?.end_freq
            };
            let chan = at_mut(&mut self.chans, ch)?;
            chan.fixed
                .get_mut(end..)
                .ok_or(INTERNAL)?
                .iter_mut()
                .for_each(|v| *v = 0);
        }
        // zero the dithered coefficients for appropriate channels (`remove_dithering`)
        let (cpl, rest) = self.chans.split_first_mut().ok_or(INTERNAL)?;
        for chan in rest.iter_mut().take(self.fbw_channels) {
            if !chan.dither && chan.in_cpl {
                for i in cpl.start_freq..cpl.end_freq {
                    if *at(&cpl.bap, i)? == 0 {
                        *at_mut(&mut chan.fixed, i)? = 0;
                    }
                }
            }
        }
        Ok(())
    }

    /// Stereo rematrixing (`do_rematrixing`, A/52 section 7.5.4).
    fn do_rematrixing(&mut self) -> Result<(), Ac3Error> {
        let end = at(&self.chans, 1)?.end_freq.min(at(&self.chans, 2)?.end_freq);
        for bnd in 0..self.num_rematrixing_bands {
            if !*at(&self.rematrixing_flags, bnd)? {
                continue;
            }
            let bndend = end.min(usize::from(*at(&REMATRIX_BAND_TAB, bnd + 1)?));
            let first = usize::from(*at(&REMATRIX_BAND_TAB, bnd)?);
            let (left, right) = self.chans.split_at_mut(2);
            let l = at_mut(left, 1)?;
            let r = at_mut(right, 0)?;
            for i in first..bndend {
                let tmp0 = *at(&l.fixed, i)?;
                let rv = *at(&r.fixed, i)?;
                *at_mut(&mut l.fixed, i)? = tmp0.wrapping_add(rv);
                *at_mut(&mut r.fixed, i)? = tmp0.wrapping_sub(rv);
            }
        }
        Ok(())
    }

    /// The coupling strategy of a block (`coupling_strategy` for AC-3).
    fn coupling_strategy(
        &mut self,
        gbc: &mut BitReader<'_>,
        blk: usize,
        stages: &mut [u8; CHANNEL_SLOTS],
    ) -> Result<(), Ac3Error> {
        let eac3 = self.e.eac3;
        stages.iter_mut().for_each(|s| *s = 3);
        if !eac3 {
            *at_mut(&mut self.cpl_in_use, blk)? = gbc.flag()?;
        }
        if *at(&self.cpl_in_use, blk)? {
            if self.channel_mode < ChannelMode::Stereo.code() {
                return Err(Ac3Error::new("coupling not allowed in mono or dual-mono"));
            }
            // enhanced coupling: FFmpeg does not parse its strategy ("TODO"), so the block fails
            if eac3 && gbc.flag()? {
                return Err(Ac3Error::new("enhanced coupling is not supported"));
            }
            // determine which channels are coupled
            if eac3 && self.channel_mode == ChannelMode::Stereo.code() {
                at_mut(&mut self.chans, 1)?.in_cpl = true;
                at_mut(&mut self.chans, 2)?.in_cpl = true;
            } else {
                for ch in 1..=self.fbw_channels {
                    at_mut(&mut self.chans, ch)?.in_cpl = gbc.flag()?;
                }
            }
            if self.channel_mode == ChannelMode::Stereo.code() {
                self.phase_flags_in_use = gbc.flag()?;
            }
            let start_subband = gbc.get(4)? as usize;
            let end_subband = if self.e.spx_in_use {
                self.e.spx_src_start_freq.saturating_sub(CPL_BASE_BIN) / 12
            } else {
                gbc.get(4)? as usize + 3
            };
            if start_subband >= end_subband {
                return Err(Ac3Error::new("invalid coupling range"));
            }
            let cpl = at_mut(&mut self.chans, CPL_CH)?;
            cpl.start_freq = start_subband * 12 + CPL_BASE_BIN;
            cpl.end_freq = end_subband * 12 + CPL_BASE_BIN;
            let (bands, sizes) = decode_band_structure(
                gbc,
                blk,
                eac3,
                start_subband,
                end_subband,
                &EAC3_DEFAULT_CPL_BAND_STRUCT,
                &mut self.cpl_band_struct,
            )?;
            self.num_cpl_bands = bands;
            for (dst, src) in self.cpl_band_sizes.iter_mut().zip(sizes.iter()).take(bands) {
                *dst = *src;
            }
        } else {
            // coupling not in use
            for ch in 1..=self.fbw_channels {
                let chan = at_mut(&mut self.chans, ch)?;
                chan.in_cpl = false;
                chan.first_cpl_coords = true;
            }
            self.first_cpl_leak = eac3;
            self.phase_flags_in_use = false;
        }
        Ok(())
    }

    /// The coupling coordinates of a block (`coupling_coordinates`, A/52 section 7.4.3).
    fn coupling_coordinates(&mut self, gbc: &mut BitReader<'_>, blk: usize) -> Result<(), Ac3Error> {
        let mut cpl_coords_exist = false;
        for ch in 1..=self.fbw_channels {
            let chan = at_mut(&mut self.chans, ch)?;
            if chan.in_cpl {
                if (self.e.eac3 && chan.first_cpl_coords) || gbc.flag()? {
                    chan.first_cpl_coords = false;
                    cpl_coords_exist = true;
                    let master_cpl_coord = 3 * gbc.get(2)? as i32;
                    for bnd in 0..self.num_cpl_bands {
                        let exp = gbc.get(4)? as i32;
                        let mant = gbc.get(4)? as i32;
                        let coord = if exp == 15 { mant << 22 } else { (mant + 16) << 21 };
                        *at_mut(&mut chan.cpl_coords, bnd)? = coord >> (exp + master_cpl_coord);
                    }
                } else if blk == 0 {
                    return Err(Ac3Error::new("new coupling coordinates must be present in block 0"));
                }
            } else {
                // channel not in coupling
                chan.first_cpl_coords = true;
            }
        }
        // phase flags
        if self.channel_mode == ChannelMode::Stereo.code() && cpl_coords_exist {
            for bnd in 0..self.num_cpl_bands {
                *at_mut(&mut self.phase_flags, bnd)? = if self.phase_flags_in_use { gbc.flag()? } else { false };
            }
        }
        Ok(())
    }
}

impl<B: Backend> Core<B> {
    /// The planes of the coded channels' current output (`outptr`), for the downmix after the transform.
    fn out_planes<'a>(
        output: &'a mut [[B::Out; AC3_BLOCK_SIZE]],
        output_buffer: &'a mut [Vec<B::Out>],
        outptr: &[OutLoc],
        blk: usize,
        count: usize,
    ) -> Result<Vec<&'a mut [B::Out]>, Ac3Error> {
        let mut scratch: Vec<Option<&mut [B::Out]>> = output.iter_mut().map(|a| Some(a.as_mut_slice())).collect();
        let range = blk * AC3_BLOCK_SIZE..(blk + 1) * AC3_BLOCK_SIZE;
        let mut frame: Vec<Option<&mut [B::Out]>> =
            output_buffer.iter_mut().map(|v| v.get_mut(range.clone())).collect();
        let mut planes = Vec::with_capacity(count);
        for loc in outptr.iter().take(count) {
            let plane = match *loc {
                OutLoc::Scratch(i) => scratch.get_mut(i).and_then(Option::take),
                OutLoc::Frame(k) => frame.get_mut(k).and_then(Option::take),
            };
            planes.push(plane.ok_or(INTERNAL)?);
        }
        Ok(planes)
    }

    /// Inverse MDCT of `channels` coded channels into their output locations (`do_imdct`).
    fn do_imdct(&mut self, channels: usize, blk: usize, offset: usize) -> Result<(), Ac3Error> {
        for ch in 1..=channels {
            let switched = at(&self.chans, ch)?.block_switch;
            let loc = *at(&self.outptr, ch - 1)?;
            let out = match loc {
                OutLoc::Scratch(i) => at_mut(&mut self.output, i)?.as_mut_slice(),
                OutLoc::Frame(k) => at_mut(&mut self.output_buffer, k)?
                    .get_mut(blk * AC3_BLOCK_SIZE..(blk + 1) * AC3_BLOCK_SIZE)
                    .ok_or(INTERNAL)?,
            };
            let coefs = at(&self.coef, ch)?;
            let delay = at_mut(&mut self.delay, ch - 1 + offset)?;
            self.backend.imdct(coefs, switched, delay, out)?;
        }
        Ok(())
    }

    /// Upmixes the delay samples from the downmixed layout back to the original channels (`ac3_upmix_delay`).
    fn upmix_delay(&mut self) -> Result<(), Ac3Error> {
        let copy = |d: &mut Vec<[B::Coef; AC3_BLOCK_SIZE]>, to: usize, from: usize| -> Result<(), Ac3Error> {
            let v = *at(d, from)?;
            *at_mut(d, to)? = v;
            Ok(())
        };
        let zero = |d: &mut Vec<[B::Coef; AC3_BLOCK_SIZE]>, i: usize| -> Result<(), Ac3Error> {
            *at_mut(d, i)? = [B::Coef::default(); AC3_BLOCK_SIZE];
            Ok(())
        };
        let d = &mut self.delay;
        match self.channel_mode {
            0 | 2 => copy(d, 1, 0)?,
            6 => {
                zero(d, 3)?;
                zero(d, 2)?;
            }
            4 => zero(d, 2)?,
            7 => {
                zero(d, 4)?;
                zero(d, 3)?;
                copy(d, 2, 1)?;
                zero(d, 1)?;
            }
            5 => {
                zero(d, 3)?;
                copy(d, 2, 1)?;
                zero(d, 1)?;
            }
            3 => {
                copy(d, 2, 1)?;
                zero(d, 1)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Decodes one audio block of an AC-3 frame (`decode_audio_block`).
    fn decode_audio_block(&mut self, gbc: &mut BitReader<'_>, blk: usize, offset: usize) -> Result<(), Ac3Error> {
        let fbw = self.fbw_channels;
        let mode = self.channel_mode;
        let mut stages = [0_u8; CHANNEL_SLOTS];

        // block switch flags and dithering flags
        let eac3 = self.e.eac3;
        let mut different_transforms = false;
        if self.e.block_switch_syntax {
            for ch in 1..=fbw {
                let flag = gbc.flag()?;
                at_mut(&mut self.chans, ch)?.block_switch = flag;
                if ch > 1 && flag != at(&self.chans, 1)?.block_switch {
                    different_transforms = true;
                }
            }
        }
        if self.e.dither_flag_syntax {
            for ch in 1..=fbw {
                at_mut(&mut self.chans, ch)?.dither = gbc.flag()?;
            }
        }

        // dynamic range
        let mut i = usize::from(mode == 0);
        loop {
            if gbc.flag()? {
                // Allow asymmetric application of DRC when drc_scale > 1: amplification of quiet sounds is enhanced
                let range_bits = gbc.get(8)?;
                let range = self.backend.range(range_bits);
                *at_mut(&mut self.dynamic_range, i)? =
                    if range_bits <= MAX_DRC_SCALED_CODE || self.opts.drc_scale <= 1.0 {
                        self.backend.scale_range(range)
                    } else {
                        range
                    };
            } else if blk == 0 {
                *at_mut(&mut self.dynamic_range, i)? = B::unity_gain();
            }
            if i == 0 {
                break;
            }
            i -= 1;
        }

        // spectral extension strategy
        if eac3 && (blk == 0 || gbc.flag()?) {
            self.e.spx_in_use = gbc.flag()?;
            if self.e.spx_in_use {
                self.spx_strategy(gbc, blk)?;
            }
        }
        if !eac3 || !self.e.spx_in_use {
            self.e.spx_in_use = false;
            for ch in 1..=fbw {
                *at_mut(&mut self.e.channel_uses_spx, ch)? = false;
                *at_mut(&mut self.e.first_spx_coords, ch)? = true;
            }
        }

        // spectral extension coordinates
        if self.e.spx_in_use {
            self.spx_coordinates(gbc)?;
        }

        // coupling strategy
        let strategy_exists = if eac3 {
            *at(&self.e.cpl_strategy_exists, blk)?
        } else {
            gbc.flag()?
        };
        if strategy_exists {
            self.coupling_strategy(gbc, blk, &mut stages)?;
        } else if !eac3 {
            if blk == 0 {
                return Err(Ac3Error::new("new coupling strategy must be present in block 0"));
            }
            let previous = *at(&self.cpl_in_use, blk - 1)?;
            *at_mut(&mut self.cpl_in_use, blk)? = previous;
        }
        let cpl_in_use = *at(&self.cpl_in_use, blk)?;
        let first_ch = usize::from(!cpl_in_use);

        // coupling coordinates
        if cpl_in_use {
            self.coupling_coordinates(gbc, blk)?;
        }

        // stereo rematrixing strategy and band structure
        if mode == ChannelMode::Stereo.code() {
            if (eac3 && blk == 0) || gbc.flag()? {
                let mut bands = 4;
                let cpl_start = at(&self.chans, CPL_CH)?.start_freq;
                if cpl_in_use && cpl_start <= 61 {
                    bands -= 1 + usize::from(cpl_start == 37);
                } else if self.e.spx_in_use && self.e.spx_src_start_freq <= 61 {
                    bands -= 1;
                }
                self.num_rematrixing_bands = bands;
                for bnd in 0..bands {
                    *at_mut(&mut self.rematrixing_flags, bnd)? = gbc.flag()?;
                }
            } else if blk == 0 {
                // "new rematrixing strategy not present in block 0": FFmpeg warns and goes on
                self.num_rematrixing_bands = 0;
            }
        }

        // exponent strategies for each channel
        for ch in first_ch..=self.channels {
            if !eac3 {
                let strategy = gbc.get(if ch == self.lfe_ch { 1 } else { 2 })? as u8;
                *at_mut(at_mut(&mut self.exp_strategy, blk)?, ch)? = strategy;
            }
            if *at(at(&self.exp_strategy, blk)?, ch)? != EXP_REUSE {
                *at_mut(&mut stages, ch)? = 3;
            }
        }

        // channel bandwidth
        for ch in 1..=fbw {
            let strategy = *at(at(&self.exp_strategy, blk)?, ch)?;
            let cpl_start = at(&self.chans, CPL_CH)?.start_freq;
            let chan = at_mut(&mut self.chans, ch)?;
            chan.start_freq = 0;
            if strategy != EXP_REUSE {
                let prev = chan.end_freq;
                if chan.in_cpl {
                    chan.end_freq = cpl_start;
                } else if *at(&self.e.channel_uses_spx, ch)? {
                    chan.end_freq = self.e.spx_src_start_freq;
                } else {
                    let bandwidth_code = gbc.get(6)? as usize;
                    if bandwidth_code > 60 {
                        return Err(Ac3Error::new("bandwidth code above 60"));
                    }
                    chan.end_freq = bandwidth_code * 3 + 73;
                }
                let group_size = 3 << (strategy - 1);
                chan.num_exp_groups = (chan.end_freq + group_size - 4) / group_size;
                if blk > 0 && chan.end_freq != prev {
                    stages.iter_mut().for_each(|s| *s = 3);
                }
            }
        }
        let cpl_strategy = *at(at(&self.exp_strategy, blk)?, CPL_CH)?;
        if cpl_in_use && cpl_strategy != EXP_REUSE {
            let cpl = at_mut(&mut self.chans, CPL_CH)?;
            cpl.num_exp_groups = (cpl.end_freq - cpl.start_freq) / (3 << (cpl_strategy - 1));
        }

        // decode exponents for each channel
        for ch in first_ch..=self.channels {
            let strategy = *at(at(&self.exp_strategy, blk)?, ch)?;
            if strategy == EXP_REUSE {
                continue;
            }
            let chan = at_mut(&mut self.chans, ch)?;
            let absexp = (gbc.get(4)? as i32) << u32::from(ch == 0);
            *at_mut(&mut chan.dexps, 0)? = absexp as i8;
            let first = chan.start_freq + usize::from(ch != 0);
            let ngrps = chan.num_exp_groups;
            let target = chan.dexps.get_mut(first..).ok_or(INTERNAL)?;
            decode_exponents(gbc, strategy, ngrps, absexp, target)?;
            if ch != CPL_CH && ch != self.lfe_ch {
                gbc.skip(2)?; // gainrng
            }
        }

        // bit allocation information
        if self.e.bit_allocation_syntax {
            if gbc.flag()? {
                let p = &mut self.bit_alloc_params;
                let shift = p.sr_shift;
                p.slow_decay = i32::from(*at(&SLOW_DECAY_TAB, gbc.get(2)? as usize)?) >> shift;
                p.fast_decay = i32::from(*at(&FAST_DECAY_TAB, gbc.get(2)? as usize)?) >> shift;
                p.slow_gain = i32::from(*at(&SLOW_GAIN_TAB, gbc.get(2)? as usize)?);
                p.db_per_bit = i32::from(*at(&DB_PER_BIT_TAB, gbc.get(2)? as usize)?);
                p.floor = i32::from(*at(&FLOOR_TAB, gbc.get(3)? as usize)?);
                for ch in first_ch..=self.channels {
                    let s = at_mut(&mut stages, ch)?;
                    *s = (*s).max(2);
                }
            } else if blk == 0 {
                return Err(Ac3Error::new("new bit allocation info must be present in block 0"));
            }
        }

        // signal-to-noise ratio offsets and fast gains (signal-to-mask ratios)
        if !eac3 || blk == 0 {
            if self.e.snr_offset_strategy != 0 && gbc.flag()? {
                let mut snr = 0;
                let csnr = (gbc.get(6)? as i32 - 15) << 4;
                for ch in first_ch..=self.channels {
                    // snr offset
                    if ch == first_ch || self.e.snr_offset_strategy == 2 {
                        snr = (csnr + gbc.get(4)? as i32) << 2;
                    }
                    let chan = at_mut(&mut self.chans, ch)?;
                    // run at least last bit allocation stage if snr offset changes
                    if blk > 0 && chan.snr_offset != snr {
                        let s = at_mut(&mut stages, ch)?;
                        *s = (*s).max(1);
                    }
                    chan.snr_offset = snr;
                    // fast gain (normal AC-3 only)
                    if !eac3 {
                        let prev = chan.fast_gain;
                        chan.fast_gain = i32::from(*at(&FAST_GAIN_TAB, gbc.get(3)? as usize)?);
                        // run last 2 bit allocation stages if fast gain changes
                        if blk > 0 && prev != chan.fast_gain {
                            let s = at_mut(&mut stages, ch)?;
                            *s = (*s).max(2);
                        }
                    }
                }
            } else if !eac3 && blk == 0 {
                return Err(Ac3Error::new("new snr offsets must be present in block 0"));
            }
        }

        // fast gain (E-AC-3 only)
        if self.e.fast_gain_syntax && gbc.flag()? {
            for ch in first_ch..=self.channels {
                let chan = at_mut(&mut self.chans, ch)?;
                let prev = chan.fast_gain;
                chan.fast_gain = i32::from(*at(&FAST_GAIN_TAB, gbc.get(3)? as usize)?);
                // run last 2 bit allocation stages if fast gain changes
                if blk > 0 && prev != chan.fast_gain {
                    let s = at_mut(&mut stages, ch)?;
                    *s = (*s).max(2);
                }
            }
        } else if eac3 && blk == 0 {
            for ch in first_ch..=self.channels {
                at_mut(&mut self.chans, ch)?.fast_gain = i32::from(*at(&FAST_GAIN_TAB, 4)?);
            }
        }

        // E-AC-3 to AC-3 converter SNR offset
        if self.e.frame_type == Eac3FrameType::Independent && eac3 && gbc.flag()? {
            gbc.skip(10)?;
        }

        // coupling leak information
        if cpl_in_use {
            if self.first_cpl_leak || gbc.flag()? {
                let fl = gbc.get(3)? as i32;
                let sl = gbc.get(3)? as i32;
                // run last 2 bit allocation stages for the coupling channel if the coupling leak changes
                if blk > 0 && (fl != self.bit_alloc_params.cpl_fast_leak || sl != self.bit_alloc_params.cpl_slow_leak) {
                    let s = at_mut(&mut stages, CPL_CH)?;
                    *s = (*s).max(2);
                }
                self.bit_alloc_params.cpl_fast_leak = fl;
                self.bit_alloc_params.cpl_slow_leak = sl;
            } else if !eac3 && blk == 0 {
                return Err(Ac3Error::new("new coupling leak info must be present in block 0"));
            }
            self.first_cpl_leak = false;
        }

        // delta bit allocation information
        if self.e.dba_syntax && gbc.flag()? {
            // delta bit allocation exists (strategy)
            for ch in first_ch..=fbw {
                let mode = DeltaStrategy::from_code(gbc.get(2)? as u8).ok_or(INTERNAL)?;
                if mode == DeltaStrategy::Reserved {
                    return Err(Ac3Error::new("delta bit allocation strategy reserved"));
                }
                at_mut(&mut self.chans, ch)?.dba_mode = mode;
                let s = at_mut(&mut stages, ch)?;
                *s = (*s).max(2);
            }
            // channel delta offset, len and bit allocation
            for ch in first_ch..=fbw {
                let chan = at_mut(&mut self.chans, ch)?;
                if chan.dba_mode == DeltaStrategy::New {
                    chan.dba_nsegs = gbc.get(3)? as usize + 1;
                    for seg in 0..chan.dba_nsegs {
                        *at_mut(&mut chan.dba_offsets, seg)? = gbc.get(5)? as u8;
                        *at_mut(&mut chan.dba_lengths, seg)? = gbc.get(4)? as u8;
                        *at_mut(&mut chan.dba_values, seg)? = gbc.get(3)? as u8;
                    }
                    // run last 2 bit allocation stages if new dba values
                    let s = at_mut(&mut stages, ch)?;
                    *s = (*s).max(2);
                }
            }
        } else if blk == 0 {
            for chan in self.chans.iter_mut().take(self.channels + 1) {
                chan.dba_mode = DeltaStrategy::None;
            }
        }

        // bit allocation
        for ch in first_ch..=self.channels {
            let stage = *at(&stages, ch)?;
            let chan = at_mut(&mut self.chans, ch)?;
            if stage > 2 {
                // exponent mapping into PSD and PSD integration
                calc_psd(
                    &chan.dexps,
                    chan.start_freq,
                    chan.end_freq,
                    &mut chan.psd,
                    &mut chan.band_psd,
                )?;
            }
            if stage > 1 {
                // excitation function, masking curve and delta bit allocation
                let dba = DeltaAllocation {
                    mode: chan.dba_mode,
                    segments: chan.dba_nsegs,
                    offsets: &chan.dba_offsets,
                    lengths: &chan.dba_lengths,
                    values: &chan.dba_values,
                };
                calc_mask(
                    &self.bit_alloc_params,
                    &chan.band_psd,
                    chan.start_freq..chan.end_freq,
                    chan.fast_gain,
                    ch == self.lfe_ch,
                    &dba,
                    &mut chan.mask,
                )?;
            }
            if stage > 0 {
                // bit allocation pointers
                let bap_tab = if *at(&self.e.channel_uses_aht, ch)? {
                    &HEBAP_TAB
                } else {
                    &BAP_TAB
                };
                bit_alloc_calc_bap(
                    &chan.mask,
                    &chan.psd,
                    chan.start_freq..chan.end_freq,
                    chan.snr_offset,
                    self.bit_alloc_params.floor,
                    bap_tab,
                    &mut chan.bap,
                )?;
            }
        }

        // unused dummy data
        if self.e.skip_syntax && gbc.flag()? {
            let skipl = gbc.get(9)? as usize;
            gbc.skip(8 * skipl)?;
        }

        // unpack the transform coefficients; this also uncouples channels if coupling is in use
        self.decode_transform_coeffs(gbc, blk)?;

        // recover coefficients if rematrixing is in use
        if mode == ChannelMode::Stereo.code() {
            self.do_rematrixing()?;
        }

        // apply scaling to coefficients (headroom, dynrng)
        for ch in 1..=self.channels {
            let audio_channel = if mode == ChannelMode::DualMono.code() && ch <= 2 {
                2 - ch
            } else {
                0
            };
            let gain = if self.opts.heavy_compr && *at(&self.compression_exists, audio_channel)? {
                *at(&self.heavy_dynamic_range, audio_channel)?
            } else {
                *at(&self.dynamic_range, audio_channel)?
            };
            let level_gain = *at(&self.level_gain, audio_channel)?;
            let src = &at(&self.chans, ch)?.fixed;
            let dst = at_mut(&mut self.coef, ch)?;
            self.backend.scale_coefs(dst, src, gain, level_gain);
        }

        // apply spectral extension to the high frequency bins
        if self.e.spx_in_use {
            self.apply_spectral_extension()?;
        }

        // downmix and MDCT. The order depends on whether block switching is used for any channel in this block,
        // because coefficients for the long and short transforms cannot be mixed.
        let downmix_output =
            self.channels != self.out_channels && !(self.output_mode & OUTPUT_LFE_ON != 0 && fbw == self.out_channels);
        if different_transforms {
            // the delay samples have already been downmixed, so upmix them to reconstruct all channels first
            if self.downmixed {
                self.downmixed = false;
                self.upmix_delay()?;
            }
            self.do_imdct(self.channels, blk, offset)?;
            if downmix_output {
                let (out_ch, in_ch) = (self.out_channels, fbw);
                let (m0, m1) = (self.downmix_coeffs[0], self.downmix_coeffs[1]);
                let rows: [&[B::Matrix]; 2] = [&m0, &m1];
                let mut planes = Self::out_planes(&mut self.output, &mut self.output_buffer, &self.outptr, blk, in_ch)?;
                self.backend
                    .downmix_out(&mut planes, &rows, out_ch, in_ch, AC3_BLOCK_SIZE)?;
            }
        } else {
            if downmix_output {
                let (out_ch, in_ch) = (self.out_channels, fbw);
                let (m0, m1) = (self.downmix_coeffs[0], self.downmix_coeffs[1]);
                let rows: [&[B::Matrix]; 2] = [&m0, &m1];
                let mut planes: Vec<&mut [B::Coef]> = self
                    .coef
                    .iter_mut()
                    .skip(1)
                    .take(in_ch)
                    .map(|a| a.as_mut_slice())
                    .collect();
                self.backend
                    .downmix_coefs(&mut planes, &rows, out_ch, in_ch, AC3_MAX_COEFS)?;
                if !self.downmixed {
                    self.downmixed = true;
                    let mut planes: Vec<&mut [B::Coef]> =
                        self.delay.iter_mut().take(in_ch).map(|a| a.as_mut_slice()).collect();
                    self.backend
                        .downmix_coefs(&mut planes, &rows, out_ch, in_ch, AC3_BLOCK_SIZE / 2)?;
                }
            }
            self.do_imdct(self.out_channels, blk, offset)?;
        }
        Ok(())
    }
}

/// What decoding one frame of a packet left behind.
enum Stage {
    /// FFmpeg skips the frame (a dependent frame without its independent frame): this many bytes of the packet are
    /// used up and there is no output.
    Skipped(usize),
    /// A frame was decoded into the output buffers.
    Done {
        /// The frame was damaged (truncated, or a block failed).
        err: bool,
    },
}

impl<B: Backend> Core<B> {
    /// Decodes the first frame in `input`, with the dependent frames that follow it in the same packet
    /// (`ac3_decode_frame`).
    fn decode(&mut self, input: &[u8]) -> Result<Decoded, DecodeError> {
        let Some(sync) = header::find_syncword(input) else {
            return Err(DecodeError::Header(HeaderError::Sync));
        };
        if sync > MAX_SYNC_OFFSET {
            return Ok(Decoded {
                consumed: sync,
                frame: None,
            });
        }
        let rest = input.get(sync..).ok_or(DecodeError::Internal("sync offset"))?;
        let mut data = rest
            .get(..rest.len().min(FRAME_BUFFER_SIZE))
            .ok_or(DecodeError::Internal("frame length"))?
            .to_vec();
        if data.len() >= 2 && data.first() == Some(&0x77) && data.get(1) == Some(&0x0b) {
            // seems to be byte-swapped AC-3
            for pair in data.chunks_exact_mut(2) {
                pair.swap(0, 1);
            }
        }
        // With consistent noise generation the dither generator is seeded from the packet. FFmpeg's parser hands the
        // decoder one frame plus the dependent frames after it, so the seed covers exactly those bytes.
        if self.opts.cons_noisegen {
            let len = packet_len(&data);
            self.dither = Lfg::from_data(data.get(..len).unwrap_or(&data));
        }

        self.superframe_size = 0;
        let full_size = rest.len();
        let mut pos = 0;
        let mut buf_size = full_size;
        let mut skip = 0;
        let mut got_independent = false;
        let mut damaged = false;
        loop {
            let frame_data = data.get(pos..).ok_or(DecodeError::Internal("frame offset"))?;
            let err = match self.decode_frame(frame_data, buf_size, got_independent)? {
                Stage::Skipped(used) => {
                    return Ok(Decoded {
                        consumed: sync + used.min(full_size),
                        frame: None,
                    });
                }
                Stage::Done { err } => err,
            };
            damaged |= err;
            // check if there is a dependent frame
            if buf_size > self.frame_size {
                if buf_size - self.frame_size <= 16 {
                    skip = buf_size - self.frame_size;
                    break;
                }
                // FFmpeg fails the whole packet when the bytes after the frame are not a header; the caller of this
                // decoder may hand over the rest of a stream, so they are simply not a dependent frame here
                let next = data
                    .get(pos + self.frame_size..)
                    .and_then(|d| header::parse_header(d).ok());
                // an incompatible dependent frame is ignored
                if let Some(next) = next
                    && next.frame_type == Eac3FrameType::Dependent
                    && usize::from(next.num_blocks) == self.num_blocks
                    && self.sample_rate == next.sample_rate
                {
                    pos += self.frame_size;
                    buf_size -= self.frame_size;
                    self.prev_output_mode = self.output_mode;
                    self.prev_bit_rate = self.bit_rate;
                    got_independent = true;
                    continue;
                }
            }
            break;
        }

        if self.sample_rate == 0 {
            return Err(DecodeError::Internal("could not determine the sample rate"));
        }
        let samples = self.num_blocks * AC3_BLOCK_SIZE;
        let offset = if self.e.frame_type == Eac3FrameType::Dependent {
            AC3_MAX_CHANNELS
        } else {
            0
        };

        // the output channels: the layout of the frame, or for a dependent frame the independent frame's layout
        // extended by the channels its custom channel map names
        let mask_mode = usize::from(self.output_mode & !OUTPUT_LFE_ON);
        let mut layout = u64::from(*at(&super::tab::CHANNEL_LAYOUT_TAB, mask_mode)?);
        if self.output_mode & OUTPUT_LFE_ON != 0 {
            layout |= 1 << 3;
        }
        let mut extended: [usize; EAC3_MAX_CHANNELS] = std::array::from_fn(|i| i);
        if self.e.frame_type == Eac3FrameType::Dependent {
            layout = self.extend_layout(offset, &mut extended)?;
        }
        let nb_channels = layout.count_ones() as usize;
        let mut planes: Vec<Vec<B::Out>> = Vec::with_capacity(nb_channels);
        for ch in 0..nb_channels {
            let map = *at(&extended, ch)?;
            let plane = at(&self.output_buffer, map)?.get(..samples).ok_or(INTERNAL)?;
            planes.push(plane.to_vec());
        }

        let used = if self.superframe_size == 0 {
            self.frame_size
        } else {
            self.superframe_size
        } + skip;
        let bit_rate = self.bit_rate + self.prev_bit_rate;
        let dialog_normalization = i8::try_from(*at(&self.dialog_normalization, 0)?).unwrap_or(0);
        let downmix = if self.channel_mode > ChannelMode::Stereo.code()
            && (self.output_mode & !OUTPUT_LFE_ON) > ChannelMode::Stereo.code()
        {
            let hdr = self.hdr.as_ref();
            Some(DownmixInfo {
                preferred_downmix: hdr.map_or(0, |h| h.preferred_downmix),
                center_mix_level: *at(&super::tab::GAIN_LEVELS, self.center_mix_level)?,
                surround_mix_level: *at(&super::tab::GAIN_LEVELS, self.surround_mix_level)?,
                lfe_mix_level_exists: hdr.is_some_and(|h| h.lfe_mix_level_exists),
            })
        } else {
            None
        };
        Ok(Decoded {
            consumed: sync + used.min(full_size),
            frame: Some(DecodedFrame {
                pcm: B::pcm(planes),
                samples_per_channel: samples,
                channel_layout: layout,
                sample_rate: self.sample_rate,
                bit_rate,
                dialog_normalization,
                damaged,
                downmix,
            }),
        })
    }

    /// The layout of a dependent frame's output and where each of its channels comes from in the output buffers
    /// (the `EAC3_FRAME_TYPE_DEPENDENT` part of `ac3_decode_frame`).
    fn extend_layout(&self, offset: usize, extended: &mut [usize; EAC3_MAX_CHANNELS]) -> Result<u64, DecodeError> {
        let bad = DecodeError::Internal("channel map");
        let prev_mode = usize::from(self.prev_output_mode & !OUTPUT_LFE_ON);
        let mut ich_layout = u64::from(*at(&super::tab::CHANNEL_LAYOUT_TAB, prev_mode)?);
        if self.prev_output_mode & OUTPUT_LFE_ON != 0 {
            ich_layout |= 1 << 3;
        }
        let cur_mode = usize::from(self.output_mode & !OUTPUT_LFE_ON);
        let channel_map_size = usize::from(*at(&super::tab::CHANNELS_TAB, cur_mode)?) + usize::from(self.lfe_on);
        let mut layout = ich_layout;
        let map_bit = |ch: usize| self.e.channel_map & (1 << (EAC3_MAX_CHANNELS - ch - 1)) != 0;
        for ch in 0..EAC3_MAX_CHANNELS {
            if map_bit(ch) {
                layout |= at(&EAC3_CUSTOM_CHANNEL_MAP_LOCATIONS, ch)?.1;
            }
        }
        if layout.count_ones() as usize > EAC3_MAX_CHANNELS {
            return Err(DecodeError::Internal("too many channels coded"));
        }

        // the position of a speaker in the layout (`av_channel_layout_index_from_channel`)
        let index_of = |speaker: u32| -> Option<usize> {
            (layout & (1_u64 << speaker) != 0).then(|| (layout & ((1_u64 << speaker) - 1)).count_ones() as usize)
        };
        let channel_map = at(at(&DEC_CHANNEL_MAP, cur_mode)?, usize::from(self.lfe_on))?;
        let mut extend = 0;
        'channels: for ch in 0..EAC3_MAX_CHANNELS {
            if !map_bit(ch) {
                continue;
            }
            let (single, speakers) = *at(&EAC3_CUSTOM_CHANNEL_MAP_LOCATIONS, ch)?;
            if single {
                let index = index_of(speakers.trailing_zeros()).ok_or(bad)?;
                if extend >= channel_map_size {
                    break 'channels;
                }
                *at_mut(extended, index)? = offset + usize::from(*at(channel_map, extend)?);
                extend += 1;
            } else {
                for speaker in 0..64 {
                    if speakers & (1_u64 << speaker) == 0 {
                        continue;
                    }
                    let index = index_of(speaker).ok_or(bad)?;
                    if extend >= channel_map_size {
                        break;
                    }
                    *at_mut(extended, index)? = offset + usize::from(*at(channel_map, extend)?);
                    extend += 1;
                }
            }
        }

        // allow downmixing to stereo or mono (`ac3_downmix`)
        let count = layout.count_ones();
        match self.opts.downmix {
            Some(Downmix::Mono) if count > 1 => layout = 1 << 2,
            Some(Downmix::Stereo) if count > 2 => layout = 0b11,
            _ => {}
        }
        Ok(layout)
    }

    /// Decodes one frame whose header starts `data` into the output buffers (`ac3_decode_frame` up to the output).
    fn decode_frame(&mut self, data: &[u8], buf_size: usize, got_independent: bool) -> Result<Stage, DecodeError> {
        let hdr = header::parse_header(data).map_err(DecodeError::Header)?;
        self.superframe_size += usize::from(hdr.frame_size);
        self.apply_header(&hdr)?;
        let mut gbc = BitReader::new(data);
        gbc.skip(hdr.bits_read)
            .map_err(|_| DecodeError::Internal("header length"))?;
        let mut err = false;
        if self.e.eac3 {
            if !B::HAS_EAC3 {
                return Err(DecodeError::Unsupported(
                    "E-AC-3 in the fixed-point decoder (FFmpeg has none)",
                ));
            }
            match self.parse_eac3_header(&mut gbc, &hdr) {
                Ok(()) => {}
                Err(HeaderStop::Unsupported(what)) => return Err(DecodeError::Unsupported(what)),
                Err(HeaderStop::Bad(_)) => err = true,
            }
        }
        // check that the reported frame size fits in the input buffer
        if usize::from(hdr.frame_size) > buf_size.min(FRAME_BUFFER_SIZE) {
            err = true;
        }
        if self.e.frame_type == Eac3FrameType::Dependent && !got_independent {
            // a dependent frame without its independent frame
            return Ok(Stage::Skipped(buf_size.min(usize::from(hdr.frame_size))));
        }
        let offset = if self.e.frame_type == Eac3FrameType::Dependent {
            AC3_MAX_CHANNELS
        } else {
            0
        };

        // channel config
        if !err || (self.channels > 0 && self.out_channels != self.channels) {
            self.out_channels = self.channels;
            self.output_mode = self.channel_mode;
            if self.lfe_on {
                self.output_mode |= OUTPUT_LFE_ON;
            }
            match self.opts.downmix {
                Some(Downmix::Mono) if self.channels > 1 => {
                    self.out_channels = 1;
                    self.output_mode = ChannelMode::Mono.code();
                }
                Some(Downmix::Stereo) if self.channels > 2 => {
                    self.out_channels = 2;
                    self.output_mode = ChannelMode::Stereo.code();
                }
                _ => {}
            }
            // set downmixing coefficients if needed
            if self.channels != self.out_channels
                && !(self.output_mode & OUTPUT_LFE_ON != 0 && self.fbw_channels == self.out_channels)
            {
                self.set_downmix_coeffs()?;
            }
        } else if self.channels == 0 {
            return Err(DecodeError::Internal("unable to determine channel mode"));
        }

        // decode the audio blocks
        let mask_mode = usize::from(self.output_mode & !OUTPUT_LFE_ON);
        let channel_map = at(at(&DEC_CHANNEL_MAP, mask_mode)?, usize::from(self.lfe_on))?;
        for ch in 0..CHANNEL_SLOTS {
            *at_mut(&mut self.outptr, ch)? = OutLoc::Scratch(ch + offset);
        }
        for ch in 0..self.channels {
            if ch < self.out_channels {
                *at_mut(&mut self.outptr, usize::from(*at(channel_map, ch)?))? = OutLoc::Frame(ch + offset);
            }
        }
        for blk in 0..self.num_blocks {
            if !err && self.decode_audio_block(&mut gbc, blk, offset).is_err() {
                err = true;
            }
            if err {
                // conceal with the previous block's output
                for k in 0..self.out_channels {
                    let k = k + offset;
                    let previous: Vec<B::Out> = if blk == 0 {
                        at(&self.output, k)?.to_vec()
                    } else {
                        at(&self.output_buffer, k)?
                            .get((blk - 1) * AC3_BLOCK_SIZE..blk * AC3_BLOCK_SIZE)
                            .ok_or(INTERNAL)?
                            .to_vec()
                    };
                    at_mut(&mut self.output_buffer, k)?
                        .get_mut(blk * AC3_BLOCK_SIZE..(blk + 1) * AC3_BLOCK_SIZE)
                        .ok_or(INTERNAL)?
                        .copy_from_slice(&previous);
                }
            }
        }
        // keep the last block for error concealment in the next frame
        for k in offset..offset + self.out_channels {
            let last: Vec<B::Out> = at(&self.output_buffer, k)?
                .get((self.num_blocks - 1) * AC3_BLOCK_SIZE..self.num_blocks * AC3_BLOCK_SIZE)
                .ok_or(INTERNAL)?
                .to_vec();
            at_mut(&mut self.output, k)?.copy_from_slice(&last);
        }
        self.hdr = Some(hdr);
        Ok(Stage::Done { err })
    }
}

/// Bytes of the frame at the start of `data` and the dependent frames right after it: what FFmpeg's parser hands the
/// decoder as one packet.
fn packet_len(data: &[u8]) -> usize {
    let mut len = 0;
    let mut first = true;
    while let Some(rest) = data.get(len..) {
        let Ok(hdr) = header::parse_header(rest) else { break };
        if !first && hdr.frame_type != Eac3FrameType::Dependent {
            break;
        }
        first = false;
        let size = usize::from(hdr.frame_size);
        if size == 0 {
            break;
        }
        len += size;
    }
    len.min(data.len())
}

/// An AC-3 decoder, float or fixed-point (FFmpeg's `ac3` and `ac3_fixed`).
pub struct Ac3Decoder {
    inner: Inner,
}

enum Inner {
    Float(Box<Core<FloatBackend>>),
    Fixed(Box<Core<FixedBackend>>),
}

impl Ac3Decoder {
    /// Creates a decoder.
    ///
    /// # Errors
    /// If an option is outside its range (`drc_scale` 0 to 6, `target_level` -31 to 0, and `target_level` only for
    /// the float decoder).
    pub fn new(opts: DecoderOptions) -> Result<Self, DecodeError> {
        if !(0.0..=6.0).contains(&opts.drc_scale) {
            return Err(DecodeError::Option("drc_scale must be between 0 and 6"));
        }
        if !(-31..=0).contains(&opts.target_level) {
            return Err(DecodeError::Option("target_level must be between -31 and 0"));
        }
        if opts.precision == Precision::Fixed && opts.target_level != 0 {
            return Err(DecodeError::Option("target_level exists only in the float decoder"));
        }
        let inner = match opts.precision {
            Precision::Float => Inner::Float(Box::new(Core::new(opts)?)),
            Precision::Fixed => Inner::Fixed(Box::new(Core::new(opts)?)),
        };
        Ok(Self { inner })
    }

    /// Decodes the first frame in `input` (a raw AC-3 stream or one packet). Frames are independent bytes in, so call
    /// again with the rest of the input at `consumed`.
    ///
    /// # Errors
    /// If there is no valid frame header, the stream is not plain AC-3, or the state is broken. A damaged frame is not an
    /// error: it is concealed and marked [`DecodedFrame::damaged`].
    pub fn decode(&mut self, input: &[u8]) -> Result<Decoded, DecodeError> {
        match &mut self.inner {
            Inner::Float(core) => core.decode(input),
            Inner::Fixed(core) => core.decode(input),
        }
    }

    /// Forgets the earlier frames (a seek).
    ///
    /// # Errors
    /// Only if the state cannot be rebuilt.
    pub fn flush(&mut self) -> Result<(), DecodeError> {
        match &mut self.inner {
            Inner::Float(core) => core.flush(),
            Inner::Fixed(core) => core.flush(),
        }
    }
}
