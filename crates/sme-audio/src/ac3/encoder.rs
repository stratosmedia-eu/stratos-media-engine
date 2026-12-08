// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000 Fabrice Bellard
// Copyright (c) 2006-2010 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) 2006-2010 Prakash Punnoor <prakash@punnoor.de>
// Copyright (c) 2012 MIPS Technologies, Inc., California.
// Copyright 2005 Balatoni Denes
// Copyright 2006 Loren Merritt
// Copyright (c) 2006-2011 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) 2011 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported to Rust (AC-3 and E-AC-3, one core for the fixed and float encoders), 2026-10-30.
// Derived from: ffmpeg/libavcodec/ac3enc.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3enc.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3enc_template.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3enc_fixed.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3enc_float.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/eac3enc.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/eac3enc.h @ 1041abdc962f
// Derived from: ffmpeg/libavutil/fixed_dsp.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/float_dsp.c @ 1041abdc962f
// The MIPS Technologies parts (libavutil/fixed_dsp.c: vector_fmul and vector_fmul_reverse) are under these terms, kept as in the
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
//! The AC-3 encoder (ATSC A/52, constant bit rate), fixed point (`ac3_fixed`) and float (`ac3`) like FFmpeg's, with
//! the same options: bit rate, cutoff, stereo rematrixing, channel coupling and the metadata (dialogue level,
//! Dolby Surround, downmix levels, mixing level, room type, A/D converter type, ...). One core serves both: only the
//! windowing and transform, the coupling arithmetic and the conversion to the 24-bit fixed coefficients differ.
//!
//! E-AC-3 (`eac3enc.c` and the `eac3` branches of `ac3enc.c`) is the same core with [`Codec::Eac3`]: float only, like
//! FFmpeg's `eac3`, one to six blocks per frame by bit rate, one CRC, frame exponent strategies, the coupling states a decoder
//! already knows, and a free bit rate (not rounded to an AC-3 rate).
//!
//! A frame in, a frame out: [`Ac3Encoder::encode_frame`] takes 1536 samples per channel in FFmpeg's channel order
//! (the planar `fltp`/`s32p` layout) and returns the bytes of one AC-3 frame.

use super::Ac3Error;
use super::bit_alloc::{BitAllocParameters, DeltaAllocation, calc_mask, calc_psd};
use super::defs::{
    AC3_BLOCK_SIZE, AC3_FRAME_SIZE, AC3_MAX_BLOCKS, AC3_MAX_CHANNELS, AC3_WINDOW_SIZE, CPL_CH, ChannelMode,
    DeltaStrategy, EXP_D15, EXP_D25, EXP_D45, EXP_NEW, EXP_REUSE, LEVEL_MINUS_3DB, LEVEL_MINUS_4POINT5DB,
    LEVEL_MINUS_6DB, LEVEL_ZERO,
};
use super::dsp::{
    bit_alloc_calc_bap, compute_mantissa_size, exponent_min, extract_exponents, float_to_fixed24,
    sum_square_butterfly_float, sum_square_butterfly_int32, update_bap_counts,
};
use super::eac3_data::FRM_EXPSTR;
use super::kbd;
use super::tab::{
    BAP_TAB, BITRATE_TAB, DB_PER_BIT_TAB, EAC3_DEFAULT_CPL_BAND_STRUCT, FAST_DECAY_TAB, FAST_GAIN_TAB, FLOOR_TAB,
    FRAME_SIZE_TAB, GAIN_LEVELS, REMATRIX_BAND_TAB, SAMPLE_RATE_TAB, SLOW_DECAY_TAB, SLOW_GAIN_TAB,
};
use crate::crc::crc16_ansi as crc16;
use crate::tx::Mdct;
use std::fmt;

/// Number of coefficients per block and channel (`AC3_MAX_COEFS`).
const COEFS: usize = 256;
/// Channels including the coupling channel at index 0.
const SLOTS: usize = AC3_MAX_CHANNELS;
/// Exponent difference threshold: new exponents are sent if their SAD exceeds this (`EXP_DIFF_THRESHOLD`).
const EXP_DIFF_THRESHOLD: i32 = 500;
/// Largest coefficient after clipping, fixed point (`COEF_MAX`).
const COEF_MAX_FIXED: i32 = 16_777_215;
/// Float version of `COEF_MAX`: 16777215 / 16777216, exact in `f32`.
const COEF_MAX_FLOAT: f32 = 16_777_215.0 / 16_777_216.0;
/// A change of the coupling coordinates above this sends new ones, fixed point (`NEW_CPL_COORD_THRESHOLD`).
const NEW_CPL_COORD_THRESHOLD_FIXED: i64 = 503_317;
/// The same for float.
const NEW_CPL_COORD_THRESHOLD_FLOAT: f64 = 0.03;
/// CRC-16 polynomial `x^16 + x^15 + x^2 + 1` (`CRC16_POLY`).
const CRC16_POLY: u32 = (1 << 0) | (1 << 2) | (1 << 15) | (1 << 16);
/// "Not set" for the integer options (`AC3ENC_OPT_NONE`, `AC3ENC_OPT_AUTO`).
pub const OPT_NONE: i32 = -1;

/// Which encoder to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    /// `ac3_fixed`: 32-bit integer samples (`s32p`), integer transform.
    Fixed,
    /// `ac3`: 32-bit float samples (`fltp`).
    Float,
}

/// Which codec: AC-3 or E-AC-3 (the E-AC-3 encoder is float only, like FFmpeg's `eac3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    /// AC-3 (`ac3`, `ac3_fixed`).
    Ac3,
    /// E-AC-3 (`eac3`).
    Eac3,
}

/// The audio service type of the stream (`AVAudioServiceType`), which sets the bit stream mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceType {
    /// Main audio service (`AV_AUDIO_SERVICE_TYPE_MAIN`).
    Main = 0,
    /// Effects.
    Effects = 1,
    /// Visually impaired.
    VisuallyImpaired = 2,
    /// Hearing impaired.
    HearingImpaired = 3,
    /// Dialogue.
    Dialogue = 4,
    /// Commentary (mono only).
    Commentary = 5,
    /// Emergency (mono only).
    Emergency = 6,
    /// Voice over (mono only).
    VoiceOver = 7,
    /// Karaoke (not mono).
    Karaoke = 8,
}

/// The AC-3 metadata and encoding options (FFmpeg's AVOptions of the same names). Integer options use
/// [`OPT_NONE`] (-1) for "not set".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metadata {
    /// Dialogue level in dB, -31 to -1 (`dialnorm`, default -31).
    pub dialogue_level: i32,
    /// Center mix level (`center_mixlev`): 0.707, 0.595 or 0.5 (default 0.595).
    pub center_mix_level: f32,
    /// Surround mix level (`surround_mixlev`): 0.707, 0.5 or 0 (default 0.5).
    pub surround_mix_level: f32,
    /// Mixing level in dB, 80 to 111 (`mixing_level`, needed with `room_type`).
    pub mixing_level: i32,
    /// Room type: 0 not indicated, 1 large, 2 small (`room_type`).
    pub room_type: i32,
    /// Copyright bit (`copyright`).
    pub copyright: i32,
    /// Original bit stream (`original`).
    pub original: i32,
    /// Dolby Surround mode: 0 not indicated, 1 off, 2 on (`dsur_mode`).
    pub dolby_surround_mode: i32,
    /// Preferred stereo downmix: 0 not indicated, 1 Lt/Rt, 2 Lo/Ro, 3 Pro Logic II (`dmix_mode`).
    pub preferred_stereo_downmix: i32,
    /// Lt/Rt center mix level (`ltrt_cmixlev`), -1 for default.
    pub ltrt_center_mix_level: f32,
    /// Lt/Rt surround mix level (`ltrt_surmixlev`), -1 for default.
    pub ltrt_surround_mix_level: f32,
    /// Lo/Ro center mix level (`loro_cmixlev`), -1 for default.
    pub loro_center_mix_level: f32,
    /// Lo/Ro surround mix level (`loro_surmixlev`), -1 for default.
    pub loro_surround_mix_level: f32,
    /// Dolby Surround EX mode: 0 not indicated, 1 off, 2 on, 3 Pro Logic IIz (`dsurex_mode`).
    pub dolby_surround_ex_mode: i32,
    /// Dolby Headphone mode: 0 not indicated, 1 off, 2 on (`dheadphone_mode`).
    pub dolby_headphone_mode: i32,
    /// A/D converter type: 0 standard, 1 HDCD (`ad_conv_type`).
    pub ad_converter_type: i32,
}

impl Default for Metadata {
    fn default() -> Self {
        Self {
            dialogue_level: -31,
            center_mix_level: LEVEL_MINUS_4POINT5DB,
            surround_mix_level: LEVEL_MINUS_6DB,
            mixing_level: OPT_NONE,
            room_type: OPT_NONE,
            copyright: OPT_NONE,
            original: OPT_NONE,
            dolby_surround_mode: OPT_NONE,
            preferred_stereo_downmix: OPT_NONE,
            ltrt_center_mix_level: -1.0,
            ltrt_surround_mix_level: -1.0,
            loro_center_mix_level: -1.0,
            loro_surround_mix_level: -1.0,
            dolby_surround_ex_mode: OPT_NONE,
            dolby_headphone_mode: OPT_NONE,
            ad_converter_type: OPT_NONE,
        }
    }
}

/// Encoder options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EncoderOptions {
    /// AC-3 or E-AC-3.
    pub codec: Codec,
    /// Fixed-point or float encoder.
    pub precision: Precision,
    /// Sample rate: 48000, 44100 or 32000.
    pub sample_rate: u32,
    /// Speaker mask of the input channels (`AV_CH_*`): mono, stereo, 3.0, 2.1, quad, 4.0, 5.0 (side or back) and the
    /// same with an LFE channel, such as 5.1.
    pub channel_layout: u64,
    /// Bit rate in bits per second, 0 for the default of the channel count (96k mono, 192k stereo, 320k 3 channels,
    /// 384k 4, 448k 5). It is rounded to the nearest AC-3 rate.
    pub bit_rate: u32,
    /// Bandwidth in Hz, 0 for the default of the bit rate (`cutoff`).
    pub cutoff: u32,
    /// Audio service type (sets the bit stream mode).
    pub service_type: ServiceType,
    /// Metadata options.
    pub metadata: Metadata,
    /// Re-read the metadata for every frame (`per_frame_metadata`); see [`Ac3Encoder::set_metadata`].
    pub allow_per_frame_metadata: bool,
    /// Stereo rematrixing (`stereo_rematrixing`, default on).
    pub stereo_rematrixing: bool,
    /// Channel coupling: -1 automatic, 0 off, 1 on (`channel_coupling`).
    pub channel_coupling: i32,
    /// Coupling start band, -1 automatic (`cpl_start_band`).
    pub cpl_start: i32,
}

impl EncoderOptions {
    /// The defaults of FFmpeg's encoders for a layout and sample rate.
    pub fn new(precision: Precision, sample_rate: u32, channel_layout: u64) -> Self {
        Self {
            codec: Codec::Ac3,
            precision,
            sample_rate,
            channel_layout,
            bit_rate: 0,
            cutoff: 0,
            service_type: ServiceType::Main,
            metadata: Metadata::default(),
            allow_per_frame_metadata: false,
            stereo_rematrixing: true,
            channel_coupling: OPT_NONE,
            cpl_start: OPT_NONE,
        }
    }
}

/// Why an encoder could not be created or a frame could not be encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    /// An option or the layout is not valid; the text names it.
    Option(&'static str),
    /// The samples passed in do not fit (wrong number of channels or too many samples, or the wrong sample type).
    Input(&'static str),
    /// The frame does not fit the bit rate: "Bit allocation failed. Try increasing the bitrate."
    BitAllocation,
    /// Broken internal state; a bug, reported instead of panicking.
    Internal(&'static str),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Option(what) => write!(f, "invalid option: {what}"),
            Self::Input(what) => write!(f, "invalid input: {what}"),
            Self::BitAllocation => write!(f, "bit allocation failed, try increasing the bit rate"),
            Self::Internal(what) => write!(f, "internal error: {what}"),
        }
    }
}

impl std::error::Error for EncodeError {}

impl From<Ac3Error> for EncodeError {
    fn from(e: Ac3Error) -> Self {
        Self::Internal(e.reason)
    }
}

/// Planar input samples in FFmpeg's channel order, one slice per channel.
#[derive(Debug, Clone, Copy)]
pub enum Samples<'a> {
    /// `fltp`, -1.0 to 1.0, for the float encoder.
    Float(&'a [&'a [f32]]),
    /// `s32p`, full scale +-2^31, for the fixed-point encoder.
    Fixed(&'a [&'a [i32]]),
}

/// Center mix level choices (`cmixlev_options`).
const CMIXLEV_OPTIONS: [f32; 3] = [LEVEL_MINUS_3DB, LEVEL_MINUS_4POINT5DB, LEVEL_MINUS_6DB];
/// Surround mix level choices (`surmixlev_options`).
const SURMIXLEV_OPTIONS: [f32; 3] = [LEVEL_MINUS_3DB, LEVEL_MINUS_6DB, LEVEL_ZERO];

/// Bandwidth code by full-bandwidth channels, sample rate code and bit rate code (`ac3_bandwidth_tab`).
const BANDWIDTH_TAB: [[[u8; 19]; 3]; 5] = [
    [
        [0, 0, 0, 12, 16, 32, 48, 48, 48, 48, 48, 48, 48, 48, 48, 48, 48, 48, 48],
        [0, 0, 0, 16, 20, 36, 56, 56, 56, 56, 56, 56, 56, 56, 56, 56, 56, 56, 56],
        [0, 0, 0, 32, 40, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60],
    ],
    [
        [0, 0, 0, 0, 0, 0, 0, 20, 24, 32, 48, 48, 48, 48, 48, 48, 48, 48, 48],
        [0, 0, 0, 0, 0, 0, 4, 24, 28, 36, 56, 56, 56, 56, 56, 56, 56, 56, 56],
        [0, 0, 0, 0, 0, 0, 20, 44, 52, 60, 60, 60, 60, 60, 60, 60, 60, 60, 60],
    ],
    [
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 16, 24, 32, 40, 48, 48, 48, 48, 48, 48],
        [0, 0, 0, 0, 0, 0, 0, 0, 4, 20, 28, 36, 44, 56, 56, 56, 56, 56, 56],
        [0, 0, 0, 0, 0, 0, 0, 0, 20, 40, 48, 60, 60, 60, 60, 60, 60, 60, 60],
    ],
    [
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 12, 24, 32, 48, 48, 48, 48, 48, 48],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 16, 28, 36, 56, 56, 56, 56, 56, 56],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 48, 60, 60, 60, 60, 60, 60, 60],
    ],
    [
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 20, 32, 40, 48, 48, 48, 48],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 12, 24, 36, 44, 56, 56, 56, 56],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 28, 44, 60, 60, 60, 60, 60, 60],
    ],
];

/// Coupling start band by channel mode (2 to 7), sample rate code and bit rate code, -1 for coupling off
/// (`ac3_coupling_start_tab`).
const COUPLING_START_TAB: [[[i8; 19]; 3]; 6] = [
    // 2/0
    [
        [0, 0, 0, 0, 0, 0, 0, 1, 1, 7, 8, 11, 12, -1, -1, -1, -1, -1, -1],
        [0, 0, 0, 0, 0, 0, 1, 3, 5, 7, 10, 12, 13, -1, -1, -1, -1, -1, -1],
        [0, 0, 0, 0, 1, 2, 2, 9, 13, 15, -1, -1, -1, -1, -1, -1, -1, -1, -1],
    ],
    // 3/0
    [
        [0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 6, 9, 11, 12, 13, -1, -1, -1, -1],
        [0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 6, 9, 11, 12, 13, -1, -1, -1, -1],
        [-1; 19],
    ],
    // 2/1
    [
        [0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 6, 9, 11, 12, 13, -1, -1, -1, -1],
        [0, 0, 0, 0, 0, 0, 0, 0, 2, 2, 6, 9, 11, 12, 13, -1, -1, -1, -1],
        [-1; 19],
    ],
    // 3/1
    [
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 2, 10, 11, 11, 12, 12, 14, -1],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 2, 10, 11, 11, 12, 12, 14, -1],
        [-1; 19],
    ],
    // 2/2
    [
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 2, 10, 11, 11, 12, 12, 14, -1],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 2, 10, 11, 11, 12, 12, 14, -1],
        [-1; 19],
    ],
    // 3/2
    [
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 6, 8, 11, 12, 12, -1, -1],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 6, 8, 11, 12, 12, -1, -1],
        [-1; 19],
    ],
];

/// Channel order of the input per channel mode and LFE: the index into the input planes of each AC-3 channel
/// (`ac3_enc_channel_map`).
const ENC_CHANNEL_MAP: [[[u8; 6]; 2]; 8] = [
    [[0, 1, 0, 0, 0, 0], [0, 1, 2, 0, 0, 0]],
    [[0, 0, 0, 0, 0, 0], [0, 1, 0, 0, 0, 0]],
    [[0, 1, 0, 0, 0, 0], [0, 1, 2, 0, 0, 0]],
    [[0, 2, 1, 0, 0, 0], [0, 2, 1, 3, 0, 0]],
    [[0, 1, 2, 0, 0, 0], [0, 1, 3, 2, 0, 0]],
    [[0, 2, 1, 3, 0, 0], [0, 2, 1, 4, 3, 0]],
    [[0, 1, 2, 3, 0, 0], [0, 1, 3, 4, 2, 0]],
    [[0, 2, 1, 3, 4, 0], [0, 2, 1, 4, 5, 3]],
];

/// Exponent strategy by the number of blocks the exponents are reused for (`exp_strategy_reuse_tab`).
const EXP_STRATEGY_REUSE_TAB: [[u8; 6]; 4] = [
    [EXP_D15, EXP_D15, EXP_D15, EXP_D15, EXP_D15, EXP_D15],
    [EXP_D15, EXP_D15, EXP_D15, EXP_D15, EXP_D15, EXP_D15],
    [EXP_D25, EXP_D25, EXP_D15, EXP_D15, EXP_D15, EXP_D15],
    [EXP_D45, EXP_D25, EXP_D25, EXP_D15, EXP_D15, EXP_D15],
];

// speaker bits of `AV_CH_*`
const CH_FRONT_LEFT: u64 = 1 << 0;
const CH_FRONT_RIGHT: u64 = 1 << 1;
const CH_FRONT_CENTER: u64 = 1 << 2;
const CH_LOW_FREQUENCY: u64 = 1 << 3;
const CH_BACK_LEFT: u64 = 1 << 4;
const CH_BACK_RIGHT: u64 = 1 << 5;
const CH_BACK_CENTER: u64 = 1 << 8;
const CH_SIDE_LEFT: u64 = 1 << 9;
const CH_SIDE_RIGHT: u64 = 1 << 10;

/// Writes bits MSB first (`PutBitContext`).
struct BitWriter {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::with_capacity(4096),
            bit_len: 0,
        }
    }

    /// Writes the low `count` bits of `value`, `count` at most 32.
    fn put(&mut self, count: u32, value: u32) {
        for i in (0..count).rev() {
            if self.bit_len % 8 == 0 {
                self.bytes.push(0);
            }
            if (value >> i) & 1 != 0
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 0x80 >> (self.bit_len % 8);
            }
            self.bit_len += 1;
        }
    }

    /// `put_sbits`: the low `count` bits of a signed value.
    fn put_signed(&mut self, count: u32, value: i32) {
        let mask = if count >= 32 { u32::MAX } else { (1_u32 << count) - 1 };
        self.put(count, (value as u32) & mask);
    }
}

/// Multiplication in GF(2)[x] modulo the CRC polynomial (`mul_poly`).
fn mul_poly(mut a: u32, mut b: u32, poly: u32) -> u32 {
    let mut c = 0;
    while a != 0 {
        if a & 1 != 0 {
            c ^= b;
        }
        a >>= 1;
        b <<= 1;
        if b & (1 << 16) != 0 {
            b ^= poly;
        }
    }
    c
}

/// `a` to the power `n` modulo the CRC polynomial (`pow_poly`).
fn pow_poly(mut a: u32, mut n: u32, poly: u32) -> u32 {
    let mut r = 1;
    while n != 0 {
        if n & 1 != 0 {
            r = mul_poly(r, a, poly);
        }
        a = mul_poly(a, a, poly);
        n >>= 1;
    }
    r
}

/// Floor of the square root, `ff_sqrt`.
fn ff_sqrt(a: u32) -> u32 {
    a.isqrt()
}

/// Number of exponent groups by coupling, exponent strategy and number of coefficients (`exponent_group_tab`).
fn exponent_groups(cpl: bool, strategy: u8, nb_coefs: usize) -> usize {
    let strategy = usize::from(strategy);
    if !cpl && strategy == 1 && nb_coefs == 7 {
        return 2; // LFE
    }
    if !(1..=3).contains(&strategy) || !(12..256).contains(&nb_coefs) {
        return 0;
    }
    let grpsize = 3_usize << (strategy - 1);
    if cpl {
        nb_coefs / grpsize
    } else {
        (nb_coefs + grpsize - 4) / grpsize
    }
}

/// `validate_float_option`: index of the list entry within 0.01 of `v`, or -1.
fn validate_float_option(v: f32, list: &[f32]) -> i32 {
    for (i, &item) in list.iter().enumerate() {
        if f64::from(v) < f64::from(item) + 0.01 && f64::from(v) > f64::from(item) - 0.01 {
            return i32::try_from(i).unwrap_or(-1);
        }
    }
    -1
}

/// `validate_mix_level`: snaps `param` to the list; returns the code.
fn validate_mix_level(param: &mut f32, list: &[f32], default_value: i32, min_value: i32) -> i32 {
    let mut mixlev = validate_float_option(*param, list);
    if mixlev < min_value {
        mixlev = default_value;
    }
    *param = at(list, usize::try_from(mixlev).unwrap_or(0));
    mixlev
}

/// What the metadata options turn into (`opt->audio_production_info` and friends, with the validated values).
#[derive(Debug, Clone, Copy, Default)]
struct Derived {
    audio_production_info: bool,
    extended_bsi_1: bool,
    extended_bsi_2: bool,
    eac3_mixing_metadata: bool,
    eac3_info_metadata: bool,
}

/// Per-block state (`AC3Block`).
#[derive(Clone)]
struct Block {
    new_rematrixing_strategy: bool,
    num_rematrixing_bands: usize,
    rematrixing_flags: Arr<bool, 4>,
    new_cpl_strategy: bool,
    cpl_in_use: bool,
    channel_in_cpl: Arr<bool, SLOTS>,
    num_cpl_channels: usize,
    new_cpl_coords: Arr<u8, SLOTS>,
    cpl_master_exp: Arr<u8, SLOTS>,
    new_snr_offsets: bool,
    new_cpl_leak: u8,
    end_freq: Arr<usize, SLOTS>,
    grouped_exp: Tab<Arr<u8, 128>>,
    psd: Tab<Arr<i16, COEFS>>,
    band_psd: Tab<Arr<i16, 64>>,
    mask: Tab<Arr<i16, 64>>,
    qmant: Tab<Arr<u16, COEFS>>,
    cpl_coord_exp: Tab<Arr<u8, 16>>,
    cpl_coord_mant: Tab<Arr<u8, 16>>,
}

impl Block {
    fn new() -> Self {
        Self {
            new_rematrixing_strategy: false,
            num_rematrixing_bands: 0,
            rematrixing_flags: Arr::new(false),
            new_cpl_strategy: false,
            cpl_in_use: false,
            channel_in_cpl: Arr::new(false),
            num_cpl_channels: 0,
            new_cpl_coords: Arr::new(0),
            cpl_master_exp: Arr::new(0),
            new_snr_offsets: false,
            new_cpl_leak: 0,
            end_freq: Arr::new(0),
            grouped_exp: Tab::new(Arr::new(0), SLOTS + 1),
            psd: Tab::new(Arr::new(0), SLOTS + 1),
            band_psd: Tab::new(Arr::new(0), SLOTS + 1),
            mask: Tab::new(Arr::new(0), SLOTS + 1),
            qmant: Tab::new(Arr::new(0), SLOTS + 1),
            cpl_coord_exp: Tab::new(Arr::new(0), SLOTS + 1),
            cpl_coord_mant: Tab::new(Arr::new(0), SLOTS + 1),
        }
    }
}

/// The transform and windowing of one precision.
enum Transform {
    Fixed { window: Tab<i32>, mdct: Mdct<i32> },
    Float { window: Tab<f32>, mdct: Mdct<f32> },
}

/// Grouped mantissa state while quantizing one block (`AC3Mant`): where the open 3-, 5- and 11-level groups started.
#[derive(Default)]
struct MantGroups {
    qmant1: Option<(usize, usize)>,
    qmant2: Option<(usize, usize)>,
    qmant4: Option<(usize, usize)>,
    mant1_cnt: u8,
    mant2_cnt: u8,
    mant4_cnt: u8,
}

/// The AC-3 encoder, fixed point or float (FFmpeg's `ac3_fixed` and `ac3`).
pub struct Ac3Encoder {
    precision: Precision,
    transform: Transform,
    // options and what they were validated to
    options: EncoderOptions,
    metadata: Metadata,
    derived: Derived,
    nb_channels: usize,
    bitstream_id: u8,
    bitstream_mode: u8,
    bit_rate: u32,
    sample_rate: u32,
    num_blocks: usize,
    /// Codec: E-AC-3 when true.
    eac3: bool,
    /// `numblkscod`.
    num_blks_code: usize,
    /// Samples per channel in a frame.
    frame_len: usize,
    /// Frames given to the encoder so far (`avctx->frame_num`).
    frame_num: u64,
    /// E-AC-3: one frame exponent strategy per channel instead of one per block.
    use_frame_exp_strategy: bool,
    frame_exp_strategy: Arr<u8, SLOTS>,
    frame_size_min: usize,
    frame_size: usize,
    frame_size_code: usize,
    crc_inv: Arr<u32, 2>,
    bits_written: i64,
    samples_written: i64,
    fbw_channels: usize,
    channels: usize,
    lfe_on: bool,
    lfe_channel: usize,
    has_center: bool,
    has_surround: bool,
    channel_mode: u8,
    channel_map: Arr<u8, 6>,
    center_mix_level: i32,
    surround_mix_level: i32,
    ltrt_center_mix_level: i32,
    ltrt_surround_mix_level: i32,
    loro_center_mix_level: i32,
    loro_surround_mix_level: i32,
    cutoff: u32,
    bandwidth_code: usize,
    start_freq: Arr<usize, SLOTS>,
    cpl_end_freq: usize,
    cpl_on: bool,
    cpl_enabled: bool,
    num_cpl_subbands: usize,
    num_cpl_bands: usize,
    cpl_band_sizes: Arr<u8, 18>,
    rematrixing_enabled: bool,
    slow_gain_code: u32,
    slow_decay_code: u32,
    fast_decay_code: u32,
    db_per_bit_code: u32,
    floor_code: u32,
    bit_alloc: BitAllocParameters,
    coarse_snr_offset: i32,
    fast_gain_code: Arr<usize, SLOTS>,
    fine_snr_offset: Arr<i32, SLOTS>,
    frame_bits_fixed: i32,
    frame_bits: i32,
    exponent_bits: i32,
    // sample history and per-frame data: `[channel][block]` flattened as `(blocks * channel + block) * 256`
    planar_float: Tab<Arr<f32, AC3_BLOCK_SIZE>>,
    planar_fixed: Tab<Arr<i32, AC3_BLOCK_SIZE>>,
    mdct_float: Tab<f32>,
    fixed_coef: Tab<i32>,
    exp: Tab<u8>,
    bap_buffer: Tab<u8>,
    bap1_buffer: Tab<u8>,
    exp_strategy: Arr<Arr<u8, AC3_MAX_BLOCKS>, SLOTS>,
    exp_ref_block: Arr<Arr<usize, AC3_MAX_BLOCKS>, SLOTS>,
    blocks: Tab<Block>,
}

/// A fixed-size array whose indexing cannot panic: an index past the end reads, or writes to, a spare element
/// (no panicking index in library code). The encoder's arrays are sized by construction, so
/// the spare is never reached unless there is a bug.
#[derive(Debug, Clone, Copy)]
struct Arr<T: Copy, const N: usize> {
    items: [T; N],
    spare: T,
}

impl<T: Copy, const N: usize> Arr<T, N> {
    fn new(value: T) -> Self {
        Self {
            items: [value; N],
            spare: value,
        }
    }

    fn from_array(items: [T; N], spare: T) -> Self {
        Self { items, spare }
    }

    fn as_slice(&self) -> &[T] {
        &self.items
    }

    fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.items
    }

    fn iter(&self) -> std::slice::Iter<'_, T> {
        self.items.iter()
    }

    /// Copies `src` into the array from `offset`, as far as it fits.
    fn write_at(&mut self, offset: usize, src: &[T]) {
        for (dst, &value) in self.items.iter_mut().skip(offset).zip(src) {
            *dst = value;
        }
    }
}

impl<T: Copy, const N: usize> std::ops::Index<usize> for Arr<T, N> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        self.items.get(i).unwrap_or(&self.spare)
    }
}

impl<T: Copy, const N: usize> std::ops::IndexMut<usize> for Arr<T, N> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        let Self { items, spare } = self;
        items.get_mut(i).unwrap_or(spare)
    }
}

/// A growable table with the same non-panicking indexing as [`Arr`], and range access that yields an empty slice
/// instead of panicking.
#[derive(Debug, Clone)]
struct Tab<T: Clone> {
    items: Vec<T>,
    spare: T,
}

impl<T: Clone> Tab<T> {
    fn new(value: T, len: usize) -> Self {
        Self {
            items: vec![value.clone(); len],
            spare: value,
        }
    }

    fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.items.iter_mut()
    }

    /// Copies `src` into the table from `offset`, as far as it fits.
    fn write_at(&mut self, offset: usize, src: &[T]) {
        for (dst, value) in self.items.iter_mut().skip(offset).zip(src) {
            *dst = value.clone();
        }
    }
}

impl<T: Clone> std::ops::Index<usize> for Tab<T> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        self.items.get(i).unwrap_or(&self.spare)
    }
}

impl<T: Clone> std::ops::IndexMut<usize> for Tab<T> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        let Self { items, spare } = self;
        items.get_mut(i).unwrap_or(spare)
    }
}

impl<T: Copy, const N: usize> std::ops::Index<std::ops::Range<usize>> for Arr<T, N> {
    type Output = [T];

    fn index(&self, r: std::ops::Range<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Copy, const N: usize> std::ops::IndexMut<std::ops::Range<usize>> for Arr<T, N> {
    fn index_mut(&mut self, r: std::ops::Range<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

impl<T: Clone> std::ops::Index<std::ops::Range<usize>> for Tab<T> {
    type Output = [T];

    fn index(&self, r: std::ops::Range<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Clone> std::ops::IndexMut<std::ops::Range<usize>> for Tab<T> {
    fn index_mut(&mut self, r: std::ops::Range<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

impl<T: Copy, const N: usize> std::ops::Index<std::ops::RangeTo<usize>> for Arr<T, N> {
    type Output = [T];

    fn index(&self, r: std::ops::RangeTo<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Copy, const N: usize> std::ops::IndexMut<std::ops::RangeTo<usize>> for Arr<T, N> {
    fn index_mut(&mut self, r: std::ops::RangeTo<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

impl<T: Copy, const N: usize> std::ops::Index<std::ops::RangeFrom<usize>> for Arr<T, N> {
    type Output = [T];

    fn index(&self, r: std::ops::RangeFrom<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Copy, const N: usize> std::ops::IndexMut<std::ops::RangeFrom<usize>> for Arr<T, N> {
    fn index_mut(&mut self, r: std::ops::RangeFrom<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

impl<T: Clone> std::ops::Index<std::ops::RangeTo<usize>> for Tab<T> {
    type Output = [T];

    fn index(&self, r: std::ops::RangeTo<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Clone> std::ops::IndexMut<std::ops::RangeTo<usize>> for Tab<T> {
    fn index_mut(&mut self, r: std::ops::RangeTo<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

impl<T: Clone> std::ops::Index<std::ops::RangeFrom<usize>> for Tab<T> {
    type Output = [T];

    fn index(&self, r: std::ops::RangeFrom<usize>) -> &[T] {
        self.items.get(r).unwrap_or(&[])
    }
}

impl<T: Clone> std::ops::IndexMut<std::ops::RangeFrom<usize>> for Tab<T> {
    fn index_mut(&mut self, r: std::ops::RangeFrom<usize>) -> &mut [T] {
        self.items.get_mut(r).unwrap_or(&mut [])
    }
}

/// The input channel order of a channel mode with or without LFE (`ac3_enc_channel_map[mode][lfe]`).
fn channel_map_of(channel_mode: u8, lfe: bool) -> Arr<u8, 6> {
    let row = ENC_CHANNEL_MAP
        .get(usize::from(channel_mode))
        .and_then(|m| m.get(usize::from(lfe)))
        .copied()
        .unwrap_or([0; 6]);
    Arr::from_array(row, 0)
}

/// `table[i][j]` for a constant table, 0 past the end.
fn at2<T: Copy + Default, const A: usize, const B: usize>(table: &[[T; B]; A], i: usize, j: usize) -> T {
    table.get(i).and_then(|row| row.get(j)).copied().unwrap_or_default()
}

/// `table[i][j][k]` for a constant table, 0 past the end.
fn at3<T: Copy + Default, const A: usize, const B: usize, const C: usize>(
    table: &[[[T; C]; B]; A],
    i: usize,
    j: usize,
    k: usize,
) -> T {
    table
        .get(i)
        .and_then(|plane| plane.get(j))
        .and_then(|row| row.get(k))
        .copied()
        .unwrap_or_default()
}

/// `table[i]` for a constant table, 0 (the default) past the end.
fn at<T: Copy + Default>(table: &[T], i: usize) -> T {
    table.get(i).copied().unwrap_or_default()
}

/// Index of the coefficients of a channel and block in the flat arrays (`[channel][block][256]`).
fn coef_at(num_blocks: usize, ch: usize, blk: usize) -> usize {
    (num_blocks * ch + blk) * COEFS
}

fn check_range(ok: bool, what: &'static str) -> Result<(), EncodeError> {
    if ok { Ok(()) } else { Err(EncodeError::Option(what)) }
}

/// Channel mode and LFE of a speaker mask (`set_channel_info`), `None` if the layout is not one of the encoder's.
fn channel_info(mask: u64) -> Option<(u8, bool)> {
    let lfe = mask & CH_LOW_FREQUENCY != 0;
    let fbw = mask & !CH_LOW_FREQUENCY;
    let l_r = CH_FRONT_LEFT | CH_FRONT_RIGHT;
    let mode = match fbw {
        CH_FRONT_CENTER => ChannelMode::Mono,
        m if m == l_r => ChannelMode::Stereo,
        m if m == l_r | CH_FRONT_CENTER => ChannelMode::ThreeFront,
        m if m == l_r | CH_BACK_CENTER => ChannelMode::TwoFrontOneRear,
        m if m == l_r | CH_FRONT_CENTER | CH_BACK_CENTER => ChannelMode::ThreeFrontOneRear,
        m if m == l_r | CH_BACK_LEFT | CH_BACK_RIGHT || m == l_r | CH_SIDE_LEFT | CH_SIDE_RIGHT => {
            ChannelMode::TwoFrontTwoRear
        }
        m if m == l_r | CH_FRONT_CENTER | CH_SIDE_LEFT | CH_SIDE_RIGHT
            || m == l_r | CH_FRONT_CENTER | CH_BACK_LEFT | CH_BACK_RIGHT =>
        {
            ChannelMode::ThreeFrontTwoRear
        }
        _ => return None,
    };
    Some((mode.code(), lfe))
}

impl Ac3Encoder {
    /// Creates an encoder.
    ///
    /// # Errors
    /// If an option or the layout is not valid, or the bit rate is not one the AC-3 sample rate can carry.
    pub fn new(options: EncoderOptions) -> Result<Self, EncodeError> {
        let m = options.metadata;
        check_range(
            (-31..=-1).contains(&m.dialogue_level),
            "dialnorm must be between -31 and -1",
        )?;
        check_range(
            (0.0..=1.0).contains(&m.center_mix_level),
            "center_mixlev must be between 0 and 1",
        )?;
        check_range(
            (0.0..=1.0).contains(&m.surround_mix_level),
            "surround_mixlev must be between 0 and 1",
        )?;
        check_range(
            (-1..=111).contains(&m.mixing_level),
            "mixing_level must be between -1 and 111",
        )?;
        check_range((-1..=2).contains(&m.room_type), "room_type must be between -1 and 2")?;
        check_range((-1..=1).contains(&m.copyright), "copyright must be between -1 and 1")?;
        check_range((-1..=1).contains(&m.original), "original must be between -1 and 1")?;
        check_range(
            (-1..=2).contains(&m.dolby_surround_mode),
            "dsur_mode must be between -1 and 2",
        )?;
        check_range(
            (-1..=3).contains(&m.preferred_stereo_downmix),
            "dmix_mode must be between -1 and 3",
        )?;
        for level in [
            m.ltrt_center_mix_level,
            m.ltrt_surround_mix_level,
            m.loro_center_mix_level,
            m.loro_surround_mix_level,
        ] {
            check_range(
                (-1.0..=2.0).contains(&level),
                "extended mix levels must be between -1 and 2",
            )?;
        }
        check_range(
            (-1..=3).contains(&m.dolby_surround_ex_mode),
            "dsurex_mode must be between -1 and 3",
        )?;
        check_range(
            (-1..=2).contains(&m.dolby_headphone_mode),
            "dheadphone_mode must be between -1 and 2",
        )?;
        check_range(
            (-1..=1).contains(&m.ad_converter_type),
            "ad_conv_type must be between -1 and 1",
        )?;
        check_range(
            (-1..=1).contains(&options.channel_coupling),
            "channel_coupling must be between -1 and 1",
        )?;
        check_range(
            (-1..=15).contains(&options.cpl_start),
            "cpl_start_band must be between -1 and 15",
        )?;

        let (channel_mode, lfe_on) =
            channel_info(options.channel_layout).ok_or(EncodeError::Option("unsupported channel layout"))?;
        let nb_channels = options.channel_layout.count_ones() as usize;
        let fbw_channels = nb_channels - usize::from(lfe_on);
        let sr_code = SAMPLE_RATE_TAB
            .iter()
            .position(|&r| r == options.sample_rate && r != 0)
            .ok_or(EncodeError::Option("sample rate must be 48000, 44100 or 32000"))?;

        // select a default bit rate if not set by the user
        let mut bit_rate = i64::from(options.bit_rate);
        if bit_rate == 0 {
            bit_rate = match fbw_channels {
                1 => 96_000,
                2 => 192_000,
                3 => 320_000,
                4 => 384_000,
                _ => 448_000,
            };
        }
        let eac3 = options.codec == Codec::Eac3;
        if eac3 && options.precision != Precision::Float {
            return Err(EncodeError::Option("the E-AC-3 encoder is float only"));
        }
        let rate_i = i64::from(options.sample_rate);
        let (best_br, num_blks_code, num_blocks, frame_size_code, frame_size_min);
        if eac3 {
            // the bit rate sets the number of blocks: six when it fits (E-AC-3 frames are up to 2048 words)
            let mut code = 3_usize;
            let (mut min_br, mut max_br);
            let mut blocks;
            loop {
                blocks = at(&[1_i64, 2, 3, 6], code);
                let frame_samples = AC3_BLOCK_SIZE as i64 * blocks;
                max_br = 2048 * rate_i / frame_samples * 16;
                min_br = ((rate_i + (frame_samples - 1)) / frame_samples) * 16;
                if bit_rate <= max_br || code == 0 {
                    break;
                }
                code -= 1;
            }
            if bit_rate < min_br || bit_rate > max_br {
                return Err(EncodeError::Option("invalid bit rate for this sample rate"));
            }
            num_blks_code = code;
            num_blocks = blocks as usize;
            let frame_samples = AC3_BLOCK_SIZE as i64 * blocks;
            // words per frame for the selected bit rate
            let mut wpf = (bit_rate / 16) * frame_samples / rate_i;
            // the closest AC-3 bit rate code, for the bandwidth and coupling tables
            let (mut min_code, mut min_dist) = (0_usize, i64::MAX);
            for (i, &kbps) in BITRATE_TAB.iter().enumerate() {
                let dist = (i64::from(kbps) * 1000 - bit_rate).abs();
                if dist < min_dist {
                    (min_code, min_dist) = (i, dist);
                }
            }
            frame_size_code = min_code << 1;
            // make sure the minimum frame size is below the average frame size
            while wpf > 1 && wpf * rate_i / AC3_FRAME_SIZE as i64 * 16 > bit_rate {
                wpf -= 1;
            }
            frame_size_min = 2 * usize::try_from(wpf).unwrap_or(2);
            best_br = bit_rate;
        } else {
            // validate bit rate: the nearest AC-3 rate
            let (mut best, mut best_code, mut best_diff) = (0_i64, 0_usize, i64::MAX);
            for (i, &kbps) in BITRATE_TAB.iter().enumerate() {
                let br = i64::from(kbps) * 1000;
                let diff = (br - bit_rate).abs();
                if diff < best_diff {
                    (best, best_code, best_diff) = (br, i, diff);
                }
                if best_diff == 0 {
                    break;
                }
            }
            best_br = best;
            frame_size_code = best_code << 1;
            frame_size_min = 2 * usize::from(at2(&FRAME_SIZE_TAB, frame_size_code, sr_code));
            num_blks_code = 3;
            num_blocks = 6;
        }

        let cutoff = options.cutoff.min(options.sample_rate >> 1);
        let transform = match options.precision {
            Precision::Fixed => {
                let table: Vec<i32> = kbd::window_float(5.0, AC3_BLOCK_SIZE)
                    .iter()
                    .map(|&w| (w * (1 << 22) as f32).round_ties_even() as i32)
                    .collect();
                let window = Tab::new(0, table.len());
                let window = {
                    let mut w = window;
                    w.write_at(0, &table);
                    w
                };
                let mdct =
                    Mdct::<i32>::new(AC3_BLOCK_SIZE, false, -1.0).map_err(|_| EncodeError::Internal("transform"))?;
                Transform::Fixed { window, mdct }
            }
            Precision::Float => {
                let scale = (-2.0_f64 / AC3_WINDOW_SIZE as f64) as f32;
                let mdct =
                    Mdct::<f32>::new(AC3_BLOCK_SIZE, false, scale).map_err(|_| EncodeError::Internal("transform"))?;
                let table = kbd::window_float(5.0, AC3_BLOCK_SIZE);
                let mut window = Tab::new(0.0, table.len());
                window.write_at(0, &table);
                Transform::Float { window, mdct }
            }
        };

        let channels = nb_channels;
        let total = COEFS * num_blocks * (channels + 1);
        let bit_alloc = BitAllocParameters {
            sr_code,
            ..BitAllocParameters::default()
        };
        let mut enc = Self {
            precision: options.precision,
            transform,
            options,
            metadata: m,
            derived: Derived::default(),
            nb_channels,
            bitstream_id: if eac3 { 16 } else { 8 },
            bitstream_mode: 0,
            bit_rate: u32::try_from(best_br).unwrap_or(0),
            sample_rate: options.sample_rate,
            num_blocks,
            eac3,
            num_blks_code,
            frame_len: AC3_BLOCK_SIZE * num_blocks,
            frame_num: 0,
            use_frame_exp_strategy: false,
            frame_exp_strategy: Arr::new(0),
            frame_size_min,
            frame_size: frame_size_min,
            frame_size_code,
            crc_inv: Arr::new(0),
            bits_written: 0,
            samples_written: 0,
            fbw_channels,
            channels,
            lfe_on,
            lfe_channel: if lfe_on { fbw_channels + 1 } else { 0 },
            has_center: channel_mode & 1 != 0 && channel_mode != ChannelMode::Mono.code(),
            has_surround: channel_mode & 4 != 0,
            channel_mode,
            channel_map: channel_map_of(channel_mode, lfe_on),
            center_mix_level: 0,
            surround_mix_level: 0,
            ltrt_center_mix_level: 0,
            ltrt_surround_mix_level: 0,
            loro_center_mix_level: 0,
            loro_surround_mix_level: 0,
            cutoff,
            bandwidth_code: 0,
            start_freq: Arr::new(0),
            cpl_end_freq: 0,
            cpl_on: false,
            cpl_enabled: false,
            num_cpl_subbands: 0,
            num_cpl_bands: 0,
            cpl_band_sizes: Arr::new(0),
            rematrixing_enabled: false,
            slow_gain_code: 0,
            slow_decay_code: 0,
            fast_decay_code: 0,
            db_per_bit_code: 0,
            floor_code: 0,
            bit_alloc,
            coarse_snr_offset: 0,
            fast_gain_code: Arr::new(0),
            fine_snr_offset: Arr::new(0),
            frame_bits_fixed: 0,
            frame_bits: 0,
            exponent_bits: 0,
            planar_float: Tab::new(Arr::new(0.0), channels),
            planar_fixed: Tab::new(Arr::new(0), channels),
            mdct_float: Tab::new(0.0, total),
            fixed_coef: Tab::new(0, total),
            exp: Tab::new(0, total),
            bap_buffer: Tab::new(0, total),
            bap1_buffer: Tab::new(0, total),
            exp_strategy: Arr::new(Arr::new(0)),
            exp_ref_block: Arr::new(Arr::new(0)),
            blocks: Tab::new(Block::new(), num_blocks),
        };
        enc.validate_metadata()?;
        enc.rematrixing_enabled = options.stereo_rematrixing && channel_mode == ChannelMode::Stereo.code();
        enc.cpl_enabled = options.channel_coupling != 0 && channel_mode >= ChannelMode::Stereo.code();
        enc.bitstream_mode = if options.service_type == ServiceType::Karaoke {
            7
        } else {
            options.service_type as u8
        };
        // crc_inv for both possible frame sizes (E-AC-3 has one CRC at the end and no use for it)
        if !eac3 {
            let frame_size_58 = (((enc.frame_size >> 2) + (enc.frame_size >> 4)) << 1) as u32;
            enc.crc_inv[0] = pow_poly(CRC16_POLY >> 1, 8 * frame_size_58 - 16, CRC16_POLY);
            if sr_code == 1 {
                let size = enc.frame_size + 2;
                let frame_size_58 = (((size >> 2) + (size >> 4)) << 1) as u32;
                enc.crc_inv[1] = pow_poly(CRC16_POLY >> 1, 8 * frame_size_58 - 16, CRC16_POLY);
            }
        }
        enc.set_bandwidth();
        enc.bit_alloc_init();
        Ok(enc)
    }

    /// Samples per channel in a frame. AC-3 uses 1536, and E-AC-3 uses the configured block count.
    pub fn frame_samples(&self) -> usize {
        self.frame_len
    }

    /// Samples of delay at the start of the stream (`initial_padding`, 256).
    pub fn initial_padding(&self) -> usize {
        AC3_BLOCK_SIZE
    }

    /// The bit rate in bits per second. AC-3 rounds to the nearest coded rate.
    pub fn bit_rate(&self) -> u32 {
        self.bit_rate
    }

    /// Number of channels the encoder takes.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Replaces the metadata for the next frames; only with [`EncoderOptions::allow_per_frame_metadata`].
    ///
    /// # Errors
    /// If per-frame metadata is not allowed, a value is out of range, or the combination is invalid.
    pub fn set_metadata(&mut self, metadata: Metadata) -> Result<(), EncodeError> {
        if !self.options.allow_per_frame_metadata {
            return Err(EncodeError::Option("per_frame_metadata is off"));
        }
        let mut probe = self.options;
        probe.metadata = metadata;
        Self::new(probe)?;
        self.metadata = metadata;
        Ok(())
    }

    /// Validates the metadata options and derives what the bit stream needs (`ac3_validate_metadata`).
    fn validate_metadata(&mut self) -> Result<(), EncodeError> {
        let service = self.options.service_type;
        let eac3 = self.eac3;
        let mut d = Derived::default();
        let mode = self.channel_mode;
        let opt = &mut self.metadata;

        // determine mixing metadata / xbsi1 use
        if mode > ChannelMode::Stereo.code() && opt.preferred_stereo_downmix != OPT_NONE {
            d.extended_bsi_1 = true;
            d.eac3_mixing_metadata = true;
        }
        if self.has_center && (opt.ltrt_center_mix_level >= 0.0 || opt.loro_center_mix_level >= 0.0) {
            d.extended_bsi_1 = true;
            d.eac3_mixing_metadata = true;
        }
        if self.has_surround && (opt.ltrt_surround_mix_level >= 0.0 || opt.loro_surround_mix_level >= 0.0) {
            d.extended_bsi_1 = true;
            d.eac3_mixing_metadata = true;
        }

        if eac3 {
            // determine info metadata use
            if service != ServiceType::Main {
                d.eac3_info_metadata = true;
            }
            if opt.copyright != OPT_NONE || opt.original != OPT_NONE {
                d.eac3_info_metadata = true;
            }
            if mode == ChannelMode::Stereo.code()
                && (opt.dolby_headphone_mode != OPT_NONE || opt.dolby_surround_mode != OPT_NONE)
            {
                d.eac3_info_metadata = true;
            }
            if mode >= ChannelMode::TwoFrontTwoRear.code() && opt.dolby_surround_ex_mode != OPT_NONE {
                d.eac3_info_metadata = true;
            }
            if opt.mixing_level != OPT_NONE || opt.room_type != OPT_NONE || opt.ad_converter_type != OPT_NONE {
                d.audio_production_info = true;
                d.eac3_info_metadata = true;
            }
        } else {
            // determine audio production info use
            if opt.mixing_level != OPT_NONE || opt.room_type != OPT_NONE {
                d.audio_production_info = true;
            }
            // determine xbsi2 use
            if mode >= ChannelMode::TwoFrontTwoRear.code() && opt.dolby_surround_ex_mode != OPT_NONE {
                d.extended_bsi_2 = true;
            }
            if mode == ChannelMode::Stereo.code() && opt.dolby_headphone_mode != OPT_NONE {
                d.extended_bsi_2 = true;
            }
            if opt.ad_converter_type != OPT_NONE {
                d.extended_bsi_2 = true;
            }
        }

        // validate AC-3 mixing levels
        if !eac3 {
            if self.has_center {
                self.center_mix_level = validate_mix_level(&mut opt.center_mix_level, &CMIXLEV_OPTIONS, 1, 0);
            }
            if self.has_surround {
                self.surround_mix_level = validate_mix_level(&mut opt.surround_mix_level, &SURMIXLEV_OPTIONS, 1, 0);
            }
        }

        // validate extended bsi 1 / mixing metadata
        if d.extended_bsi_1 || d.eac3_mixing_metadata {
            // default preferred stereo downmix
            if opt.preferred_stereo_downmix == OPT_NONE {
                opt.preferred_stereo_downmix = 0;
            }
            let ext = &GAIN_LEVELS[..8];
            if !eac3 || self.has_center {
                self.ltrt_center_mix_level = validate_mix_level(&mut opt.ltrt_center_mix_level, ext, 5, 0);
                self.loro_center_mix_level = validate_mix_level(&mut opt.loro_center_mix_level, ext, 5, 0);
            }
            if !eac3 || self.has_surround {
                self.ltrt_surround_mix_level = validate_mix_level(&mut opt.ltrt_surround_mix_level, ext, 6, 3);
                self.loro_surround_mix_level = validate_mix_level(&mut opt.loro_surround_mix_level, ext, 6, 3);
            }
        }

        // validate audio service type / channels combination
        let invalid = (service == ServiceType::Karaoke && self.nb_channels == 1)
            || (matches!(
                service,
                ServiceType::Commentary | ServiceType::Emergency | ServiceType::VoiceOver
            ) && self.nb_channels > 1);
        if invalid {
            return Err(EncodeError::Option(
                "invalid audio service type for the specified number of channels",
            ));
        }

        // validate extended bsi 2 / info metadata
        if d.extended_bsi_2 || d.eac3_info_metadata {
            if opt.dolby_headphone_mode == OPT_NONE {
                opt.dolby_headphone_mode = 0;
            }
            if opt.dolby_surround_ex_mode == OPT_NONE {
                opt.dolby_surround_ex_mode = 0;
            }
            if opt.ad_converter_type == OPT_NONE {
                opt.ad_converter_type = 0;
            }
        }

        // copyright & original defaults, and the dolby surround mode default
        if !eac3 || d.eac3_info_metadata {
            if opt.copyright == OPT_NONE {
                opt.copyright = 0;
            }
            if opt.original == OPT_NONE {
                opt.original = 1;
            }
            if opt.dolby_surround_mode == OPT_NONE {
                opt.dolby_surround_mode = 0;
            }
        }

        // validate audio production info
        if d.audio_production_info {
            if opt.mixing_level == OPT_NONE {
                return Err(EncodeError::Option("mixing_level must be set if room_type is set"));
            }
            if opt.mixing_level < 80 {
                return Err(EncodeError::Option(
                    "invalid mixing level, must be between 80 dB and 111 dB",
                ));
            }
            // default room type
            if opt.room_type == OPT_NONE {
                opt.room_type = 0;
            }
        }

        // set bitstream id for alternate bitstream syntax
        if !eac3 && (d.extended_bsi_1 || d.extended_bsi_2) {
            self.bitstream_id = 6;
        }
        self.derived = d;
        Ok(())
    }

    /// Sets the bandwidth, the channels' coefficient counts and the coupling band layout (`set_bandwidth`).
    fn set_bandwidth(&mut self) {
        let sr_code = self.bit_alloc.sr_code;
        let br_code = self.frame_size_code / 2;
        if self.cutoff != 0 {
            // bandwidth from the user-specified cutoff frequency
            let fbw_coeffs = (u64::from(self.cutoff) * 2 * COEFS as u64 / u64::from(self.sample_rate)) as i64;
            self.bandwidth_code = ((fbw_coeffs - 73) / 3).clamp(0, 60) as usize;
        } else {
            self.bandwidth_code = usize::from(at3(&BANDWIDTH_TAB, self.fbw_channels - 1, sr_code, br_code));
        }
        let end = self.bandwidth_code * 3 + 73;
        for ch in 1..=self.fbw_channels {
            self.start_freq[ch] = 0;
            for block in self.blocks.iter_mut() {
                block.end_freq[ch] = end;
            }
        }
        // LFE channel always has 7 coefs
        if self.lfe_on {
            self.start_freq[self.lfe_channel] = 0;
            for block in self.blocks.iter_mut() {
                block.end_freq[self.lfe_channel] = 7;
            }
        }
        // initialize coupling strategy
        let mut cpl_start = 0;
        if self.cpl_enabled {
            if self.options.cpl_start != OPT_NONE {
                cpl_start = self.options.cpl_start;
            } else {
                cpl_start = i32::from(at3(
                    &COUPLING_START_TAB,
                    usize::from(self.channel_mode) - 2,
                    sr_code,
                    br_code,
                ));
                if cpl_start < 0 {
                    if self.options.channel_coupling == OPT_NONE {
                        self.cpl_enabled = false;
                    } else {
                        cpl_start = 15;
                    }
                }
            }
        }
        if self.cpl_enabled {
            let cpl_end_band = self.bandwidth_code / 4 + 3;
            let cpl_start_band = (cpl_start.max(0) as usize).min(cpl_end_band - 1).min(15);
            self.num_cpl_subbands = cpl_end_band - cpl_start_band;
            self.num_cpl_bands = 1;
            let mut band = 0;
            self.cpl_band_sizes[0] = 12;
            for i in cpl_start_band + 1..cpl_end_band {
                if at(&EAC3_DEFAULT_CPL_BAND_STRUCT, i) != 0 {
                    self.cpl_band_sizes[band] += 12;
                } else {
                    self.num_cpl_bands += 1;
                    band += 1;
                    self.cpl_band_sizes[band] = 12;
                }
            }
            self.start_freq[CPL_CH] = cpl_start_band * 12 + 37;
            self.cpl_end_freq = cpl_end_band * 12 + 37;
            for block in self.blocks.iter_mut() {
                block.end_freq[CPL_CH] = self.cpl_end_freq;
            }
        }
    }

    /// Default bit allocation parameters and the frame bits that depend on fixed parameters (`bit_alloc_init`).
    fn bit_alloc_init(&mut self) {
        self.slow_decay_code = 2;
        self.fast_decay_code = 1;
        self.slow_gain_code = 1;
        self.db_per_bit_code = if self.eac3 { 2 } else { 3 };
        self.floor_code = 7;
        self.fast_gain_code = Arr::new(4);
        // initial snr offset
        self.coarse_snr_offset = 40;
        self.bit_alloc.slow_decay = i32::from(at(&SLOW_DECAY_TAB, self.slow_decay_code as usize));
        self.bit_alloc.fast_decay = i32::from(at(&FAST_DECAY_TAB, self.fast_decay_code as usize));
        self.bit_alloc.slow_gain = i32::from(at(&SLOW_GAIN_TAB, self.slow_gain_code as usize));
        self.bit_alloc.db_per_bit = i32::from(at(&DB_PER_BIT_TAB, self.db_per_bit_code as usize));
        self.bit_alloc.floor = i32::from(at(&FLOOR_TAB, self.floor_code as usize));
        self.bit_alloc.cpl_fast_leak = 0;
        self.bit_alloc.cpl_slow_leak = 0;
        self.count_frame_bits_fixed();
    }

    /// Frame bits that depend only on fixed parameters (`count_frame_bits_fixed`).
    fn count_frame_bits_fixed(&mut self) {
        const FRAME_BITS_INC: [i32; 8] = [0, 0, 2, 2, 2, 4, 2, 4];
        // assumptions: no dynamic range codes, bit allocation parameters do not change between blocks, no delta
        // bit allocation, no skipped data, no auxiliary data, no E-AC-3 metadata
        let fbw = self.fbw_channels as i32;
        let nb = self.num_blocks as i32;
        let mut frame_bits = 16; // sync info
        if self.eac3 {
            // bit stream info header
            frame_bits += 35;
            frame_bits += 1 + 1;
            if self.num_blocks != 6 {
                frame_bits += 1;
            }
            frame_bits += 1;
            // audio frame header
            if self.num_blocks == 6 {
                frame_bits += 2;
            }
            frame_bits += 10;
            // exponent strategy (computed once at the start, when the frame strategy is not yet in use)
            if self.use_frame_exp_strategy {
                frame_bits += 5 * fbw;
            } else {
                frame_bits += nb * 2 * fbw;
            }
            if self.lfe_on {
                frame_bits += nb;
            }
            // converter exponent strategy
            if self.num_blks_code != 3 {
                frame_bits += 1;
            } else {
                frame_bits += fbw * 5;
            }
            // snr offsets
            frame_bits += 10;
            // block start info
            if self.num_blocks != 1 {
                frame_bits += 1;
            }
        } else {
            frame_bits += 49;
            frame_bits += at(&FRAME_BITS_INC, usize::from(self.channel_mode));
        }
        // audio blocks
        for blk in 0..self.num_blocks {
            if !self.eac3 {
                frame_bits += fbw; // block switch flags
                frame_bits += fbw; // dither flags
            }
            frame_bits += 1; // dynamic range
            if self.eac3 {
                frame_bits += 1; // spectral extension
            }
            if !self.eac3 {
                frame_bits += 1; // coupling strategy exists: cplstre
                frame_bits += 2 * fbw; // exponent strategy
                if self.lfe_on {
                    frame_bits += 1;
                }
                frame_bits += 1; // bit allocation params
                if blk == 0 {
                    frame_bits += 2 + 2 + 2 + 2 + 3;
                }
            }
            frame_bits += 1; // snroffste for AC-3, convsnroffste for E-AC-3
            if !self.eac3 {
                frame_bits += 1; // delta bit allocation
                frame_bits += 1; // skipped data
            }
        }
        frame_bits += 1; // auxiliary data
        frame_bits += 1 + 16; // CRC
        self.frame_bits_fixed = frame_bits;
    }

    /// Frame bits that change during encoding (`count_frame_bits`).
    fn count_frame_bits(&mut self) {
        let eac3 = self.eac3;
        let mode = self.channel_mode;
        let mut frame_bits = 0;
        if eac3 {
            if self.derived.eac3_mixing_metadata {
                if mode > ChannelMode::Stereo.code() {
                    frame_bits += 2;
                }
                if self.has_center {
                    frame_bits += 6;
                }
                if self.has_surround {
                    frame_bits += 6;
                }
                frame_bits += i32::from(self.lfe_on);
                frame_bits += 1 + 1 + 2;
                if mode < ChannelMode::Stereo.code() {
                    frame_bits += 1;
                }
                frame_bits += 1;
            }
            if self.derived.eac3_info_metadata {
                frame_bits += 3 + 1 + 1;
                if mode == ChannelMode::Stereo.code() {
                    frame_bits += 2 + 2;
                }
                if mode >= ChannelMode::TwoFrontTwoRear.code() {
                    frame_bits += 2;
                }
                frame_bits += 1;
                if self.derived.audio_production_info {
                    frame_bits += 5 + 2 + 1;
                }
                frame_bits += 1;
            }
            // coupling
            if mode > ChannelMode::Mono.code() {
                frame_bits += 1;
                for blk in 1..self.num_blocks {
                    frame_bits += 1;
                    if self.blocks[blk].new_cpl_strategy {
                        frame_bits += 1;
                    }
                }
            }
            // coupling exponent strategy
            if self.cpl_on {
                if self.use_frame_exp_strategy {
                    frame_bits += 5;
                } else {
                    for blk in 0..self.num_blocks {
                        frame_bits += 2 * i32::from(self.blocks[blk].cpl_in_use);
                    }
                }
            }
        } else {
            if self.derived.audio_production_info {
                frame_bits += 7;
            }
            if self.bitstream_id == 6 {
                if self.derived.extended_bsi_1 {
                    frame_bits += 14;
                }
                if self.derived.extended_bsi_2 {
                    frame_bits += 14;
                }
            }
        }
        for blk in 0..self.num_blocks {
            let block = &self.blocks[blk];
            // coupling strategy
            if block.new_cpl_strategy {
                if !eac3 {
                    frame_bits += 1;
                }
                if block.cpl_in_use {
                    if eac3 {
                        frame_bits += 1;
                    }
                    if !eac3 || mode != ChannelMode::Stereo.code() {
                        frame_bits += self.fbw_channels as i32;
                    }
                    if mode == ChannelMode::Stereo.code() {
                        frame_bits += 1;
                    }
                    frame_bits += 4 + 4;
                    if eac3 {
                        frame_bits += 1;
                    } else {
                        frame_bits += self.num_cpl_subbands as i32 - 1;
                    }
                }
            }
            // coupling coordinates
            if block.cpl_in_use {
                for ch in 1..=self.fbw_channels {
                    if block.channel_in_cpl[ch] {
                        if !eac3 || block.new_cpl_coords[ch] != 2 {
                            frame_bits += 1;
                        }
                        if block.new_cpl_coords[ch] != 0 {
                            frame_bits += 2;
                            frame_bits += (4 + 4) * self.num_cpl_bands as i32;
                        }
                    }
                }
            }
            // stereo rematrixing
            if mode == ChannelMode::Stereo.code() {
                if !eac3 || blk > 0 {
                    frame_bits += 1;
                }
                if block.new_rematrixing_strategy {
                    frame_bits += block.num_rematrixing_bands as i32;
                }
            }
            // bandwidth codes & gain range
            for ch in 1..=self.fbw_channels {
                if self.exp_strategy[ch][blk] != EXP_REUSE {
                    if !block.channel_in_cpl[ch] {
                        frame_bits += 6;
                    }
                    frame_bits += 2;
                }
            }
            // coupling exponent strategy
            if !eac3 && block.cpl_in_use {
                frame_bits += 2;
            }
            // snr offsets and fast gain codes
            if !eac3 && block.new_snr_offsets {
                frame_bits += 6 + (self.channels as i32 + i32::from(block.cpl_in_use)) * (4 + 3);
            }
            // coupling leak information
            if block.cpl_in_use {
                if !eac3 || block.new_cpl_leak != 2 {
                    frame_bits += 1;
                }
                if block.new_cpl_leak != 0 {
                    frame_bits += 3 + 3;
                }
            }
        }
        self.frame_bits = self.frame_bits_fixed + frame_bits;
    }
}

impl Ac3Encoder {
    /// Encodes one frame: `samples` has one plane per input channel in FFmpeg's channel order, at most
    /// [`frame_samples`](Self::frame_samples) samples each. The caller passes the last, partial frame short, as
    /// FFmpeg's encode loop does, and the encoder pads it with silence; there is no flush call, because the encoder
    /// has no delay to drain (like FFmpeg's, it has no `AV_CODEC_CAP_DELAY`). Returns the bytes of the AC-3 frame.
    ///
    /// # Errors
    /// If the planes do not fit, the sample type is not the encoder's, or the frame cannot be fitted to the bit rate.
    pub fn encode_frame(&mut self, samples: Samples<'_>) -> Result<Vec<u8>, EncodeError> {
        if self.options.allow_per_frame_metadata {
            self.validate_metadata()?;
        }
        if self.bit_alloc.sr_code == 1 || self.eac3 {
            self.adjust_frame_size();
        }
        self.encode_frame_data(samples)?;
        self.apply_rematrixing();
        self.process_exponents()?;
        self.compute_bit_allocation()?;
        self.group_exponents();
        self.quantize_mantissas();
        let frame = self.output_frame();
        // `avctx->frame_num` counts the frames before this one while the frame header is written
        self.frame_num += 1;
        Ok(frame)
    }

    /// Adjusts the frame size so that the average bit rate matches the target (`ac3_adjust_frame_size`); only needed
    /// for 44.1 kHz.
    fn adjust_frame_size(&mut self) {
        let (bit_rate, sample_rate) = (i64::from(self.bit_rate), i64::from(self.sample_rate));
        while self.bits_written >= bit_rate && self.samples_written >= sample_rate {
            self.bits_written -= bit_rate;
            self.samples_written -= sample_rate;
        }
        let longer = self.bits_written * sample_rate < self.samples_written * bit_rate;
        self.frame_size = self.frame_size_min + 2 * usize::from(longer);
        self.bits_written += self.frame_size as i64 * 8;
        self.samples_written += (AC3_BLOCK_SIZE * self.num_blocks) as i64;
    }

    /// Window, transform, coupling and rematrixing decisions for the frame's input (`encode_frame` of the template).
    fn encode_frame_data(&mut self, samples: Samples<'_>) -> Result<(), EncodeError> {
        self.apply_mdct(samples)?;
        self.cpl_on = self.cpl_enabled;
        self.compute_coupling_strategy();
        if self.cpl_on {
            match self.precision {
                Precision::Fixed => self.apply_channel_coupling_fixed()?,
                Precision::Float => self.apply_channel_coupling_float()?,
            }
        }
        self.compute_rematrixing_strategy()?;
        if self.precision == Precision::Float {
            // scale the MDCT coefficients from float to 24-bit fixed point
            let chan_size = COEFS * self.num_blocks;
            let cpl = usize::from(self.cpl_on);
            let start = chan_size * (1 - cpl);
            let len = chan_size * (self.channels + cpl);
            float_to_fixed24(
                &mut self.fixed_coef[start..start + len],
                &self.mdct_float[start..start + len],
            )?;
        }
        Ok(())
    }

    /// Applies the KBD window and the MDCT to the input samples (`apply_mdct`).
    fn apply_mdct(&mut self, samples: Samples<'_>) -> Result<(), EncodeError> {
        let frame = self.frame_len;
        let nb = self.num_blocks;
        match (&mut self.transform, samples) {
            (Transform::Float { window, mdct }, Samples::Float(planes)) => {
                if planes.len() != self.channels || planes.iter().any(|p| p.len() > frame) {
                    return Err(EncodeError::Input(
                        "expected one plane of at most one frame of samples per channel",
                    ));
                }
                for ch in 0..self.channels {
                    let plane = planes
                        .get(usize::from(self.channel_map[ch]))
                        .copied()
                        .ok_or(EncodeError::Input("missing channel"))?;
                    let mut input = Tab::new(0.0_f32, frame);
                    input.write_at(0, plane);
                    let mut previous = self.planar_float[ch];
                    let mut windowed: Arr<f32, AC3_WINDOW_SIZE> = Arr::new(0.0);
                    for blk in 0..nb {
                        let current = &input[blk * AC3_BLOCK_SIZE..(blk + 1) * AC3_BLOCK_SIZE];
                        for (i, (&cur, &prev)) in current.iter().zip(previous.iter()).enumerate() {
                            windowed[i] = prev * window[i];
                            // vector_fmul_reverse: the window runs backwards
                            windowed[AC3_BLOCK_SIZE + i] = cur * window[AC3_BLOCK_SIZE - 1 - i];
                        }
                        let at = coef_at(nb, ch + 1, blk);
                        mdct.transform(&mut self.mdct_float[at..at + COEFS], windowed.as_slice())
                            .map_err(|_| EncodeError::Internal("transform"))?;
                        previous.write_at(0, current);
                    }
                    // store the last 256 samples of the frame
                    self.planar_float[ch] = previous;
                }
            }
            (Transform::Fixed { window, mdct }, Samples::Fixed(planes)) => {
                if planes.len() != self.channels || planes.iter().any(|p| p.len() > frame) {
                    return Err(EncodeError::Input(
                        "expected one plane of at most one frame of samples per channel",
                    ));
                }
                let mul = |a: i32, b: i32| ((i64::from(a) * i64::from(b) + 0x4000_0000) >> 31) as i32;
                for ch in 0..self.channels {
                    let plane = planes
                        .get(usize::from(self.channel_map[ch]))
                        .copied()
                        .ok_or(EncodeError::Input("missing channel"))?;
                    let mut input = Tab::new(0_i32, frame);
                    input.write_at(0, plane);
                    let mut previous = self.planar_fixed[ch];
                    let mut windowed: Arr<i32, AC3_WINDOW_SIZE> = Arr::new(0);
                    for blk in 0..nb {
                        let current = &input[blk * AC3_BLOCK_SIZE..(blk + 1) * AC3_BLOCK_SIZE];
                        for (i, (&cur, &prev)) in current.iter().zip(previous.iter()).enumerate() {
                            windowed[i] = mul(prev, window[i]);
                            windowed[AC3_BLOCK_SIZE + i] = mul(cur, window[AC3_BLOCK_SIZE - 1 - i]);
                        }
                        let at = coef_at(nb, ch + 1, blk);
                        mdct.transform(&mut self.fixed_coef[at..at + COEFS], windowed.as_slice())
                            .map_err(|_| EncodeError::Internal("transform"))?;
                        previous.write_at(0, current);
                    }
                    self.planar_fixed[ch] = previous;
                }
            }
            _ => return Err(EncodeError::Input("the samples are not of the encoder's type")),
        }
        Ok(())
    }

    /// Sets the initial coupling strategy before the coupling analysis (`ff_ac3_compute_coupling_strategy`).
    fn compute_coupling_strategy(&mut self) {
        // set coupling use flags for each block/channel
        for block in self.blocks.iter_mut() {
            for ch in 1..=self.fbw_channels {
                block.channel_in_cpl[ch] = self.cpl_on;
            }
        }
        // enable coupling for each block if at least 2 channels have coupling enabled for that block
        let mut got_cpl_snr = false;
        let mut num_cpl_blocks = 0;
        for blk in 0..self.num_blocks {
            let previous = if blk > 0 {
                Some(self.blocks[blk - 1].channel_in_cpl)
            } else {
                None
            };
            let block = &mut self.blocks[blk];
            block.num_cpl_channels = (1..=self.fbw_channels).filter(|&ch| block.channel_in_cpl[ch]).count();
            block.cpl_in_use = block.num_cpl_channels > 1;
            num_cpl_blocks += usize::from(block.cpl_in_use);
            if !block.cpl_in_use {
                block.num_cpl_channels = 0;
                for ch in 1..=self.fbw_channels {
                    block.channel_in_cpl[ch] = false;
                }
            }
            block.new_cpl_strategy = blk == 0;
            if let Some(prev) = previous
                && (1..=self.fbw_channels).any(|ch| block.channel_in_cpl[ch] != prev[ch])
            {
                block.new_cpl_strategy = true;
            }
            block.new_cpl_leak = u8::from(block.new_cpl_strategy);
            if blk == 0 || (block.cpl_in_use && !got_cpl_snr) {
                block.new_snr_offsets = true;
                if block.cpl_in_use {
                    got_cpl_snr = true;
                }
            } else {
                block.new_snr_offsets = false;
            }
        }
        if num_cpl_blocks == 0 {
            self.cpl_on = false;
        }
        // set bandwidth for each channel
        for block in self.blocks.iter_mut() {
            for ch in 1..=self.fbw_channels {
                block.end_freq[ch] = if block.channel_in_cpl[ch] {
                    self.start_freq[CPL_CH]
                } else {
                    self.bandwidth_code * 3 + 73
                };
            }
        }
    }

    /// The range of coefficients the coupling channel is computed over, aligned like the C code (`cpl_start` and
    /// `num_cpl_coefs` of `apply_channel_coupling`).
    fn coupling_span(&self) -> (usize, usize) {
        let cpl_start = self.start_freq[CPL_CH] - 1;
        let num_cpl_coefs = (self.num_cpl_subbands * 12 + 1).div_ceil(32) * 32;
        (COEFS.min(cpl_start + num_cpl_coefs) - num_cpl_coefs, num_cpl_coefs)
    }

    /// Determines which blocks send new coupling coordinates (the second part of `apply_channel_coupling`), given the
    /// per-block coordinate difference function.
    fn new_coupling_coords(&mut self, differs: impl Fn(usize, usize) -> bool) {
        for blk in 0..self.num_blocks {
            let prev = if blk > 0 {
                Some(self.blocks[blk - 1].clone_flags())
            } else {
                None
            };
            let block = &mut self.blocks[blk];
            block.new_cpl_coords = Arr::new(0);
            if !block.cpl_in_use {
                continue;
            }
            // send new coordinates if this is the first block, if the previous block did not use coupling but this
            // block does, the channels using coupling have changed, or the coordinates changed by more than a
            // threshold
            match prev {
                Some((prev_in_use, prev_in_cpl)) if prev_in_use => {
                    for ch in 1..=self.fbw_channels {
                        if !block.channel_in_cpl[ch] {
                            continue;
                        }
                        if !prev_in_cpl[ch] || differs(blk, ch) {
                            block.new_cpl_coords[ch] = 1;
                        }
                    }
                }
                _ => {
                    for ch in 1..=self.fbw_channels {
                        block.new_cpl_coords[ch] = 1;
                    }
                }
            }
        }
    }

    /// Calculates the coupling channel and the coupling coordinates, fixed point (`apply_channel_coupling`).
    fn apply_channel_coupling_fixed(&mut self) -> Result<(), EncodeError> {
        let nb = self.num_blocks;
        let (cpl_start, num_cpl_coefs) = self.coupling_span();
        let mut cpl_coords: Arr<Arr<Arr<i32, 16>, SLOTS>, AC3_MAX_BLOCKS> = Arr::new(Arr::new(Arr::new(0)));
        let mut energy: Arr<Arr<Arr<i64, 16>, SLOTS>, AC3_MAX_BLOCKS> = Arr::new(Arr::new(Arr::new(0)));

        // calculate the coupling channel from the full-bandwidth channels
        for blk in 0..nb {
            if !self.blocks[blk].cpl_in_use {
                continue;
            }
            let at = coef_at(nb, CPL_CH, blk) + cpl_start;
            self.fixed_coef[at..at + num_cpl_coefs].fill(0);
            for ch in 1..=self.fbw_channels {
                if !self.blocks[blk].channel_in_cpl[ch] {
                    continue;
                }
                let from = coef_at(nb, ch, blk) + cpl_start;
                for i in 0..num_cpl_coefs {
                    let v = self.fixed_coef[from + i];
                    let d = &mut self.fixed_coef[at + i];
                    *d = d.wrapping_add(v);
                }
            }
            // coefficients must be clipped in order to be encoded
            for v in &mut self.fixed_coef[at..at + num_cpl_coefs] {
                *v = (*v).clamp(-COEF_MAX_FIXED, COEF_MAX_FIXED);
            }
        }

        // calculate the energy in each band in the coupling channel and each full-bandwidth channel
        let mut bnd = 0;
        let mut i = self.start_freq[CPL_CH];
        while i < self.cpl_end_freq {
            let band_size = usize::from(self.cpl_band_sizes[bnd]);
            for ch in CPL_CH..=self.fbw_channels {
                for blk in 0..nb {
                    let block = &self.blocks[blk];
                    if !block.cpl_in_use || (ch > CPL_CH && !block.channel_in_cpl[ch]) {
                        continue;
                    }
                    let at = coef_at(nb, ch, blk);
                    for j in 0..band_size {
                        let v = i64::from(self.fixed_coef[at + i + j]);
                        energy[blk][ch][bnd] = energy[blk][ch][bnd].wrapping_add(v * v);
                    }
                }
            }
            i += band_size;
            bnd += 1;
        }

        // calculate the coupling coordinates for all blocks for all channels
        for blk in 0..nb {
            if !self.blocks[blk].cpl_in_use {
                continue;
            }
            for ch in 1..=self.fbw_channels {
                if !self.blocks[blk].channel_in_cpl[ch] {
                    continue;
                }
                for bnd in 0..self.num_cpl_bands {
                    cpl_coords[blk][ch][bnd] = calc_cpl_coord_fixed(energy[blk][ch][bnd], energy[blk][CPL_CH][bnd]);
                }
            }
        }

        // determine which blocks to send new coupling coordinates for
        let num_bands = self.num_cpl_bands;
        let coords = cpl_coords;
        self.new_coupling_coords(|blk, ch| {
            let mut diff = 0_i64;
            for bnd in 0..num_bands {
                diff = diff.wrapping_add(i64::from(coords[blk - 1][ch][bnd].wrapping_sub(coords[blk][ch][bnd])).abs());
            }
            diff /= num_bands as i64;
            diff > NEW_CPL_COORD_THRESHOLD_FIXED
        });

        self.final_coupling_coords_fixed(&mut cpl_coords, &energy)?;
        Ok(())
    }

    /// Final coupling coordinates, taking the reuse of coordinates in successive blocks into account, and their
    /// exponents and mantissas (the end of `apply_channel_coupling`, fixed point).
    fn final_coupling_coords_fixed(
        &mut self,
        cpl_coords: &mut Arr<Arr<Arr<i32, 16>, SLOTS>, AC3_MAX_BLOCKS>,
        energy: &Arr<Arr<Arr<i64, 16>, SLOTS>, AC3_MAX_BLOCKS>,
    ) -> Result<(), EncodeError> {
        let nb = self.num_blocks;
        for bnd in 0..self.num_cpl_bands {
            let mut blk = 0;
            while blk < nb {
                if !self.blocks[blk].cpl_in_use {
                    blk += 1;
                    continue;
                }
                let mut blk1 = blk + 1;
                for ch in 1..=self.fbw_channels {
                    if !self.blocks[blk].channel_in_cpl[ch] {
                        continue;
                    }
                    let mut energy_cpl = energy[blk][CPL_CH][bnd];
                    let mut energy_ch = energy[blk][ch][bnd];
                    blk1 = blk + 1;
                    while blk1 < nb && self.blocks[blk1].new_cpl_coords[ch] == 0 {
                        if self.blocks[blk1].cpl_in_use {
                            energy_cpl = energy_cpl.wrapping_add(energy[blk1][CPL_CH][bnd]);
                            energy_ch = energy_ch.wrapping_add(energy[blk1][ch][bnd]);
                        }
                        blk1 += 1;
                    }
                    cpl_coords[blk][ch][bnd] = calc_cpl_coord_fixed(energy_ch, energy_cpl);
                }
                blk = blk1;
            }
        }
        // exponents and mantissas of the coupling coordinates
        for blk in 0..nb {
            if !self.blocks[blk].cpl_in_use {
                continue;
            }
            let mut flat: Arr<i32, { AC3_MAX_CHANNELS * 16 }> = Arr::new(0);
            for ch in 1..=self.fbw_channels {
                flat.write_at((ch - 1) * 16, cpl_coords[blk][ch].as_slice());
            }
            self.coupling_coord_exponents(blk, flat.as_slice())?;
        }
        Ok(())
    }

    /// Calculates the exponents and mantissas of the coupling coordinates of a block from the 24-bit fixed
    /// coordinates `fixed` (`fbw_channels * 16` values).
    fn coupling_coord_exponents(&mut self, blk: usize, fixed: &[i32]) -> Result<(), EncodeError> {
        let count = self.fbw_channels * 16;
        let mut exps: Arr<u8, { AC3_MAX_CHANNELS * 16 }> = Arr::new(0);
        extract_exponents(exps.as_mut_slice(), fixed, count)?;
        for ch in 1..=self.fbw_channels {
            self.blocks[blk].cpl_coord_exp[ch].write_at(0, &exps[(ch - 1) * 16..ch * 16]);
        }
        for ch in 1..=self.fbw_channels {
            if self.blocks[blk].new_cpl_coords[ch] == 0 {
                continue;
            }
            let bands = self.num_cpl_bands;
            let block = &mut self.blocks[blk];
            // determine the master exponent
            let exps = &block.cpl_coord_exp[ch][..bands];
            let min_exp = i32::from(exps.iter().copied().min().unwrap_or(0));
            let max_exp = i32::from(exps.iter().copied().max().unwrap_or(0));
            let mut master_exp = ((max_exp - 15) + 2) / 3;
            master_exp = master_exp.max(0);
            while min_exp < master_exp * 3 {
                master_exp -= 1;
            }
            for e in &mut block.cpl_coord_exp[ch][..bands] {
                *e = (i32::from(*e) - master_exp * 3).clamp(0, 15) as u8;
            }
            block.cpl_master_exp[ch] = master_exp as u8;
            // quantize the mantissas
            for bnd in 0..bands {
                let cpl_exp = i32::from(block.cpl_coord_exp[ch][bnd]);
                let value = at(fixed, (ch - 1) * 16 + bnd);
                let mut cpl_mant = (((value as u32) << (5 + cpl_exp + master_exp * 3)) as i32) >> 24;
                if cpl_exp == 15 {
                    cpl_mant >>= 1;
                } else {
                    cpl_mant -= 16;
                }
                block.cpl_coord_mant[ch][bnd] = cpl_mant as u8;
            }
        }
        Ok(())
    }

    /// The float version of [`apply_channel_coupling_fixed`](Self::apply_channel_coupling_fixed).
    fn apply_channel_coupling_float(&mut self) -> Result<(), EncodeError> {
        let nb = self.num_blocks;
        let (cpl_start, num_cpl_coefs) = self.coupling_span();
        let mut cpl_coords: Arr<Arr<Arr<f32, 16>, SLOTS>, AC3_MAX_BLOCKS> = Arr::new(Arr::new(Arr::new(0.0)));
        let mut energy: Arr<Arr<Arr<f32, 16>, SLOTS>, AC3_MAX_BLOCKS> = Arr::new(Arr::new(Arr::new(0.0)));

        for blk in 0..nb {
            if !self.blocks[blk].cpl_in_use {
                continue;
            }
            let at = coef_at(nb, CPL_CH, blk) + cpl_start;
            self.mdct_float[at..at + num_cpl_coefs].fill(0.0);
            for ch in 1..=self.fbw_channels {
                if !self.blocks[blk].channel_in_cpl[ch] {
                    continue;
                }
                let from = coef_at(nb, ch, blk) + cpl_start;
                for i in 0..num_cpl_coefs {
                    let v = self.mdct_float[from + i];
                    self.mdct_float[at + i] += v;
                }
            }
            for v in &mut self.mdct_float[at..at + num_cpl_coefs] {
                *v = (*v).clamp(-COEF_MAX_FLOAT, COEF_MAX_FLOAT);
            }
        }

        let mut bnd = 0;
        let mut i = self.start_freq[CPL_CH];
        while i < self.cpl_end_freq {
            let band_size = usize::from(self.cpl_band_sizes[bnd]);
            for ch in CPL_CH..=self.fbw_channels {
                for blk in 0..nb {
                    let block = &self.blocks[blk];
                    if !block.cpl_in_use || (ch > CPL_CH && !block.channel_in_cpl[ch]) {
                        continue;
                    }
                    let at = coef_at(nb, ch, blk);
                    for j in 0..band_size {
                        let v = self.mdct_float[at + i + j];
                        energy[blk][ch][bnd] += v * v;
                    }
                }
            }
            i += band_size;
            bnd += 1;
        }

        for blk in 0..nb {
            if !self.blocks[blk].cpl_in_use {
                continue;
            }
            for ch in 1..=self.fbw_channels {
                if !self.blocks[blk].channel_in_cpl[ch] {
                    continue;
                }
                for bnd in 0..self.num_cpl_bands {
                    cpl_coords[blk][ch][bnd] = calc_cpl_coord_float(energy[blk][ch][bnd], energy[blk][CPL_CH][bnd]);
                }
            }
        }

        let num_bands = self.num_cpl_bands;
        let coords = cpl_coords;
        self.new_coupling_coords(|blk, ch| {
            let mut diff = 0.0_f32;
            for bnd in 0..num_bands {
                diff += (coords[blk - 1][ch][bnd] - coords[blk][ch][bnd]).abs();
            }
            diff /= num_bands as f32;
            f64::from(diff) > NEW_CPL_COORD_THRESHOLD_FLOAT
        });

        for bnd in 0..self.num_cpl_bands {
            let mut blk = 0;
            while blk < nb {
                if !self.blocks[blk].cpl_in_use {
                    blk += 1;
                    continue;
                }
                let mut blk1 = blk + 1;
                for ch in 1..=self.fbw_channels {
                    if !self.blocks[blk].channel_in_cpl[ch] {
                        continue;
                    }
                    let mut energy_cpl = energy[blk][CPL_CH][bnd];
                    let mut energy_ch = energy[blk][ch][bnd];
                    blk1 = blk + 1;
                    while blk1 < nb && self.blocks[blk1].new_cpl_coords[ch] == 0 {
                        if self.blocks[blk1].cpl_in_use {
                            energy_cpl += energy[blk1][CPL_CH][bnd];
                            energy_ch += energy[blk1][ch][bnd];
                        }
                        blk1 += 1;
                    }
                    cpl_coords[blk][ch][bnd] = calc_cpl_coord_float(energy_ch, energy_cpl);
                }
                blk = blk1;
            }
        }

        for blk in 0..nb {
            if !self.blocks[blk].cpl_in_use {
                continue;
            }
            let mut flat_float: Arr<f32, { AC3_MAX_CHANNELS * 16 }> = Arr::new(0.0);
            for ch in 1..=self.fbw_channels {
                flat_float.write_at((ch - 1) * 16, cpl_coords[blk][ch].as_slice());
            }
            let mut fixed: Arr<i32, { AC3_MAX_CHANNELS * 16 }> = Arr::new(0);
            let count = self.fbw_channels * 16;
            float_to_fixed24(&mut fixed[..count], &flat_float[..count])?;
            self.coupling_coord_exponents(blk, fixed.as_slice())?;
        }
        if self.eac3 {
            self.set_cpl_states();
        }
        Ok(())
    }
}

impl Block {
    /// The coupling flags a following block compares with.
    fn clone_flags(&self) -> (bool, Arr<bool, SLOTS>) {
        (self.cpl_in_use, self.channel_in_cpl)
    }
}

/// A single coupling coordinate, fixed point (`calc_cpl_coord` of `ac3enc_fixed.c`).
fn calc_cpl_coord_fixed(energy_ch: i64, energy_cpl: i64) -> i32 {
    if energy_cpl <= i64::from(COEF_MAX_FIXED) {
        1_048_576
    } else {
        let coord = (energy_ch as u64) / ((energy_cpl >> 24) as u64);
        let coord32 = coord.min(1_073_741_824) as u32;
        let coord32 = ff_sqrt(coord32) << 9;
        i32::try_from(coord32.min(COEF_MAX_FIXED as u32)).unwrap_or(COEF_MAX_FIXED)
    }
}

/// A single coupling coordinate, float (`calc_cpl_coord` of `ac3enc_float.c`).
fn calc_cpl_coord_float(energy_ch: f32, energy_cpl: f32) -> f32 {
    let mut coord = 0.125_f32;
    if energy_cpl > 0.0 {
        coord *= (energy_ch / energy_cpl).sqrt();
    }
    coord.min(COEF_MAX_FLOAT)
}

impl Ac3Encoder {
    /// Determines the rematrixing flags for each block and band (`compute_rematrixing_strategy`).
    fn compute_rematrixing_strategy(&mut self) -> Result<(), EncodeError> {
        if self.channel_mode != ChannelMode::Stereo.code() {
            return Ok(());
        }
        let nb = self.num_blocks;
        let mut previous: Option<(usize, Arr<bool, 4>)> = None;
        for blk in 0..nb {
            let mut new_strategy = blk == 0;
            let mut bands = 4;
            let start_cpl = self.start_freq[CPL_CH];
            if self.blocks[blk].cpl_in_use {
                bands -= usize::from(start_cpl <= 61);
                bands -= usize::from(start_cpl == 37);
                if let Some((prev_bands, _)) = previous
                    && bands != prev_bands
                {
                    new_strategy = true;
                }
            }
            let nb_coefs = self.blocks[blk].end_freq[1].min(self.blocks[blk].end_freq[2]);
            let mut flags = self.blocks[blk].rematrixing_flags;
            if self.rematrixing_enabled {
                for bnd in 0..bands {
                    // sum of squared coefficients for one band in one block
                    let start = usize::from(at(&REMATRIX_BAND_TAB, bnd));
                    let end = nb_coefs.min(usize::from(at(&REMATRIX_BAND_TAB, bnd + 1)));
                    let len = end.saturating_sub(start);
                    let c1 = coef_at(nb, 1, blk) + start;
                    let c2 = coef_at(nb, 2, blk) + start;
                    // compare the sums to determine if rematrixing will be used for this band
                    let use_remat = match self.precision {
                        Precision::Fixed => {
                            let sum = sum_square_butterfly_int32(&self.fixed_coef[c1..], &self.fixed_coef[c2..], len)?;
                            sum[2].min(sum[3]) < sum[0].min(sum[1])
                        }
                        Precision::Float => {
                            let sum = sum_square_butterfly_float(&self.mdct_float[c1..], &self.mdct_float[c2..], len)?;
                            sum[2].min(sum[3]) < sum[0].min(sum[1])
                        }
                    };
                    flags[bnd] = use_remat;
                    // determine if new rematrixing flags will be sent
                    if let Some((_, prev_flags)) = previous
                        && flags[bnd] != prev_flags[bnd]
                    {
                        new_strategy = true;
                    }
                }
            }
            let block = &mut self.blocks[blk];
            block.new_rematrixing_strategy = new_strategy;
            block.num_rematrixing_bands = bands;
            block.rematrixing_flags = flags;
            previous = Some((bands, flags));
        }
        Ok(())
    }

    /// Applies stereo rematrixing to the fixed-point coefficients (`ac3_apply_rematrixing`).
    fn apply_rematrixing(&mut self) {
        if !self.rematrixing_enabled {
            return;
        }
        let nb = self.num_blocks;
        let mut flags = Arr::new(false);
        for blk in 0..nb {
            let block = &self.blocks[blk];
            if block.new_rematrixing_strategy {
                flags = block.rematrixing_flags;
            }
            let nb_coefs = block.end_freq[1].min(block.end_freq[2]);
            for bnd in 0..block.num_rematrixing_bands {
                if !flags[bnd] {
                    continue;
                }
                let start = usize::from(at(&REMATRIX_BAND_TAB, bnd));
                let end = nb_coefs.min(usize::from(at(&REMATRIX_BAND_TAB, bnd + 1)));
                let (c1, c2) = (coef_at(nb, 1, blk), coef_at(nb, 2, blk));
                for i in start..end {
                    let lt = self.fixed_coef[c1 + i];
                    let rt = self.fixed_coef[c2 + i];
                    self.fixed_coef[c1 + i] = lt.wrapping_add(rt) >> 1;
                    self.fixed_coef[c2 + i] = lt.wrapping_sub(rt) >> 1;
                }
            }
        }
    }

    /// Extracts the exponents, chooses the strategies and makes the exponents what the decoder will see
    /// (`ac3_process_exponents`).
    fn process_exponents(&mut self) -> Result<(), EncodeError> {
        // extract the exponents from the fixed-point coefficients
        let ch = usize::from(!self.cpl_on);
        let chan_size = COEFS * self.num_blocks * (self.channels - ch + 1);
        let from = coef_at(self.num_blocks, ch, 0);
        extract_exponents(
            &mut self.exp[from..from + chan_size],
            &self.fixed_coef[from..from + chan_size],
            chan_size,
        )?;
        self.compute_exp_strategy();
        self.encode_exponents()
    }

    /// Calculates the exponent strategies for all channels (`compute_exp_strategy`).
    fn compute_exp_strategy(&mut self) {
        let nb = self.num_blocks;
        for ch in usize::from(!self.cpl_on)..=self.fbw_channels {
            let mut strategy: Arr<u8, AC3_MAX_BLOCKS> = Arr::new(0);
            strategy[0] = EXP_NEW;
            // estimate the variation of the exponents and decide if they should be reused in the next block
            for blk in 1..nb {
                if ch == CPL_CH {
                    if !self.blocks[blk - 1].cpl_in_use {
                        strategy[blk] = EXP_NEW;
                        continue;
                    } else if !self.blocks[blk].cpl_in_use {
                        strategy[blk] = EXP_REUSE;
                        continue;
                    }
                } else if self.blocks[blk].channel_in_cpl[ch] != self.blocks[blk - 1].channel_in_cpl[ch] {
                    strategy[blk] = EXP_NEW;
                    continue;
                }
                let (a, b) = (coef_at(nb, ch, blk), coef_at(nb, ch, blk - 1));
                // sad[0] of the motion estimation: the sum of absolute differences of 16 rows of 16 bytes
                let exp_diff: i32 = self.exp[a..a + COEFS]
                    .iter()
                    .zip(&self.exp[b..b + COEFS])
                    .map(|(&x, &y)| i32::from(x.abs_diff(y)))
                    .sum();
                strategy[blk] = EXP_REUSE;
                let bins = (self.blocks[blk].end_freq[ch] - self.start_freq[ch]) as i32;
                let send_new = if ch == CPL_CH {
                    exp_diff > EXP_DIFF_THRESHOLD * bins / COEFS as i32
                } else {
                    exp_diff > EXP_DIFF_THRESHOLD
                };
                if send_new {
                    strategy[blk] = EXP_NEW;
                }
            }
            // select the encoding strategy type: if exponents are often recoded, use a coarse encoding
            let mut blk = 0;
            while blk < nb {
                let mut blk1 = blk + 1;
                while blk1 < nb && strategy[blk1] == EXP_REUSE {
                    blk1 += 1;
                }
                strategy[blk] = at2(&EXP_STRATEGY_REUSE_TAB, self.num_blks_code, blk1 - blk - 1);
                blk = blk1;
            }
            self.exp_strategy[ch] = strategy;
        }
        if self.lfe_on {
            let ch = self.lfe_channel;
            self.exp_strategy[ch][0] = EXP_D15;
            for blk in 1..nb {
                self.exp_strategy[ch][blk] = EXP_REUSE;
            }
        }
        // for E-AC-3, determine the frame exponent strategy
        if self.eac3 {
            self.get_frame_exp_strategy();
        }
    }

    /// E-AC-3: finds a frame exponent strategy index for each channel, if the block strategies allow it
    /// (`ff_eac3_get_frame_exp_strategy`).
    fn get_frame_exp_strategy(&mut self) {
        if self.num_blocks < 6 {
            self.use_frame_exp_strategy = false;
            return;
        }
        self.use_frame_exp_strategy = true;
        for ch in usize::from(!self.cpl_on)..=self.fbw_channels {
            // the table is searched from the end: a later row wins if two rows were equal
            let found = (0..32)
                .rev()
                .find(|&i| (0..6).all(|blk| at2(&FRM_EXPSTR, i, blk) == self.exp_strategy[ch][blk]));
            match found {
                Some(i) => self.frame_exp_strategy[ch] = i as u8,
                None => {
                    self.use_frame_exp_strategy = false;
                    break;
                }
            }
        }
    }

    /// E-AC-3: marks which coupling coordinates and leak information are implied by the decoder's state
    /// (`ff_eac3_set_cpl_states`).
    fn set_cpl_states(&mut self) {
        // set first cpl coords
        let mut first_cpl_coords: Arr<bool, SLOTS> = Arr::new(true);
        for blk in 0..self.num_blocks {
            for ch in 1..=self.fbw_channels {
                if self.blocks[blk].channel_in_cpl[ch] {
                    if first_cpl_coords[ch] {
                        self.blocks[blk].new_cpl_coords[ch] = 2;
                        first_cpl_coords[ch] = false;
                    }
                } else {
                    first_cpl_coords[ch] = true;
                }
            }
        }
        // set first cpl leak
        for blk in 0..self.num_blocks {
            if self.blocks[blk].cpl_in_use {
                self.blocks[blk].new_cpl_leak = 2;
                break;
            }
        }
    }

    /// Updates the exponents to the ones the decoder will decode (`encode_exponents`).
    fn encode_exponents(&mut self) -> Result<(), EncodeError> {
        let nb = self.num_blocks;
        for ch in usize::from(!self.cpl_on)..=self.channels {
            let cpl = ch == CPL_CH;
            let mut blk = 0;
            while blk < nb {
                if cpl && !self.blocks[blk].cpl_in_use {
                    blk += 1;
                    continue;
                }
                let nb_coefs = self.blocks[blk].end_freq[ch] - self.start_freq[ch];
                let mut blk1 = blk + 1;
                // count the EXP_REUSE blocks after the current block and set the exponent reference block numbers
                self.exp_ref_block[ch][blk] = blk;
                while blk1 < nb && self.exp_strategy[ch][blk1] == EXP_REUSE {
                    self.exp_ref_block[ch][blk1] = blk;
                    blk1 += 1;
                }
                let num_reuse_blocks = blk1 - blk - 1;
                let base = coef_at(nb, ch, blk);
                let span = COEFS * (num_reuse_blocks + 1);
                // for the EXP_REUSE case select the minimum of the exponents
                exponent_min(&mut self.exp[base..base + span], num_reuse_blocks, COEFS)?;
                encode_exponents_blk_ch(
                    &mut self.exp,
                    base,
                    self.start_freq[ch],
                    nb_coefs,
                    self.exp_strategy[ch][blk],
                    cpl,
                );
                blk = blk1;
            }
        }
        Ok(())
    }

    /// Counts the exponent bits from the bandwidth, coupling and strategies (`count_exponent_bits`).
    fn count_exponent_bits(&self) -> i32 {
        let mut bit_count = 0;
        for blk in 0..self.num_blocks {
            let block = &self.blocks[blk];
            for ch in usize::from(!block.cpl_in_use)..=self.channels {
                let strategy = self.exp_strategy[ch][blk];
                if strategy == EXP_REUSE {
                    continue;
                }
                let nb_coefs = block.end_freq[ch] - self.start_freq[ch];
                let nb_groups = exponent_groups(ch == CPL_CH, strategy, nb_coefs);
                bit_count += 4 + (nb_groups as i32 * 7);
            }
        }
        bit_count
    }

    /// Groups the exponents: three delta-encoded exponents in each 7-bit group (`ac3_group_exponents`).
    fn group_exponents(&mut self) {
        let nb = self.num_blocks;
        for blk in 0..nb {
            for ch in usize::from(!self.blocks[blk].cpl_in_use)..=self.channels {
                let strategy = self.exp_strategy[ch][blk];
                if strategy == EXP_REUSE {
                    continue;
                }
                let cpl = usize::from(ch == CPL_CH);
                let group_size = usize::from(strategy) + usize::from(strategy == EXP_D45);
                let nb_groups =
                    exponent_groups(cpl == 1, strategy, self.blocks[blk].end_freq[ch] - self.start_freq[ch]);
                let base = coef_at(nb, ch, blk);
                let mut p = self.start_freq[ch] - cpl;
                // DC exponent
                let mut exp1 = i32::from(self.exp[base + p]);
                p += 1;
                self.blocks[blk].grouped_exp[ch][0] = exp1 as u8;
                // the remaining exponents are delta encoded
                for i in 1..=nb_groups {
                    let mut deltas = [0_i32; 3];
                    for delta in &mut deltas {
                        let exp0 = exp1;
                        exp1 = i32::from(self.exp[base + p]);
                        p += group_size;
                        *delta = exp1 - exp0 + 2;
                    }
                    self.blocks[blk].grouped_exp[ch][i] = (((deltas[0] * 5 + deltas[1]) * 5) + deltas[2]) as u8;
                }
            }
        }
    }

    /// Calculates the exponents' power spectral density and the masking curve (`bit_alloc_masking`).
    fn bit_alloc_masking(&mut self) -> Result<(), EncodeError> {
        let nb = self.num_blocks;
        for blk in 0..nb {
            for ch in usize::from(!self.blocks[blk].cpl_in_use)..=self.channels {
                // psd and mask are only needed for the bap, which is not calculated for reused exponents
                if self.exp_strategy[ch][blk] == EXP_REUSE {
                    continue;
                }
                let base = coef_at(nb, ch, blk);
                let mut exp = [0_i8; COEFS];
                for (d, &s) in exp.iter_mut().zip(&self.exp[base..base + COEFS]) {
                    *d = s as i8;
                }
                let end = self.blocks[blk].end_freq[ch];
                let block = &mut self.blocks[blk];
                calc_psd(
                    &exp,
                    self.start_freq[ch],
                    end,
                    block.psd[ch].as_mut_slice(),
                    block.band_psd[ch].as_mut_slice(),
                )?;
                let dba = DeltaAllocation {
                    mode: DeltaStrategy::None,
                    segments: 0,
                    offsets: &[],
                    lengths: &[],
                    values: &[],
                };
                calc_mask(
                    &self.bit_alloc,
                    block.band_psd[ch].as_slice(),
                    self.start_freq[ch]..end,
                    i32::from(at(&FAST_GAIN_TAB, self.fast_gain_code[ch])),
                    ch == self.lfe_channel && self.lfe_on,
                    &dba,
                    block.mask[ch].as_mut_slice(),
                )?;
            }
        }
        Ok(())
    }

    /// Counts the mantissa bits of the frame from the bap values (`count_mantissa_bits`).
    fn count_mantissa_bits(&self) -> Result<i32, EncodeError> {
        let nb = self.num_blocks;
        // padded to the next whole group size when the bits are counted
        let mut mant_cnt: Arr<Arr<u16, 16>, AC3_MAX_BLOCKS> = Arr::new(Arr::new(0));
        for blk in 0..AC3_MAX_BLOCKS {
            mant_cnt[blk][1] = 2;
            mant_cnt[blk][2] = 2;
            mant_cnt[blk][4] = 1;
        }
        let max_end_freq = self.bandwidth_code * 3 + 73;
        for ch in usize::from(!self.cpl_enabled)..=self.channels {
            let start = self.start_freq[ch];
            for blk in 0..nb {
                let block = &self.blocks[blk];
                if ch == CPL_CH && !block.cpl_in_use {
                    continue;
                }
                let at = coef_at(nb, ch, self.exp_ref_block[ch][blk]);
                let end = max_end_freq.min(block.end_freq[ch]);
                update_bap_counts(&mut mant_cnt[blk].items, &self.bap_buffer[at + start..at + end])?;
            }
        }
        let rows: [[u16; 16]; AC3_MAX_BLOCKS] = std::array::from_fn(|b| mant_cnt[b].items);
        Ok(compute_mantissa_size(&rows))
    }

    /// Runs the bit allocation with a given SNR offset (0 to 1023) and returns the mantissa bits that would need
    /// (`bit_alloc`).
    fn bit_alloc(&mut self, snr_offset: i32) -> Result<i32, EncodeError> {
        let nb = self.num_blocks;
        let snr_offset = (snr_offset - 240) * 4;
        for blk in 0..nb {
            for ch in usize::from(!self.blocks[blk].cpl_in_use)..=self.channels {
                // the only bit allocation parameters that vary across the blocks are the exponents, so the pointers
                // are reused whenever the exponents are
                if self.exp_strategy[ch][blk] != EXP_REUSE {
                    let block = &self.blocks[blk];
                    let at = coef_at(nb, ch, self.exp_ref_block[ch][blk]);
                    bit_alloc_calc_bap(
                        block.mask[ch].as_slice(),
                        block.psd[ch].as_slice(),
                        self.start_freq[ch]..block.end_freq[ch],
                        snr_offset,
                        self.bit_alloc.floor,
                        &BAP_TAB,
                        &mut self.bap_buffer[at..at + COEFS],
                    )?;
                }
            }
        }
        self.count_mantissa_bits()
    }

    /// Constant bit rate allocation: the largest SNR offset that lets the data fit in the frame
    /// (`cbr_bit_allocation`).
    fn cbr_bit_allocation(&mut self) -> Result<(), EncodeError> {
        let bits_left = 8 * self.frame_size as i32 - (self.frame_bits + self.exponent_bits);
        if bits_left < 0 {
            return Err(EncodeError::BitAllocation);
        }
        let mut snr_offset = self.coarse_snr_offset << 4;
        // if the previous frame's SNR offset was 1023, check if this frame can use it too
        if (snr_offset | self.fine_snr_offset[1]) == 1023 && self.bit_alloc(1023)? <= bits_left {
            return Ok(());
        }
        while snr_offset >= 0 && self.bit_alloc(snr_offset)? > bits_left {
            snr_offset -= 64;
        }
        if snr_offset < 0 {
            return Err(EncodeError::BitAllocation);
        }
        std::mem::swap(&mut self.bap_buffer, &mut self.bap1_buffer);
        let mut snr_incr = 64;
        while snr_incr > 0 {
            while snr_offset + snr_incr <= 1023 && self.bit_alloc(snr_offset + snr_incr)? <= bits_left {
                snr_offset += snr_incr;
                std::mem::swap(&mut self.bap_buffer, &mut self.bap1_buffer);
            }
            snr_incr >>= 2;
        }
        std::mem::swap(&mut self.bap_buffer, &mut self.bap1_buffer);

        self.coarse_snr_offset = snr_offset >> 4;
        for ch in usize::from(!self.cpl_on)..=self.channels {
            self.fine_snr_offset[ch] = snr_offset & 0xF;
        }
        Ok(())
    }

    /// The bit allocation search (`ac3_compute_bit_allocation`).
    fn compute_bit_allocation(&mut self) -> Result<(), EncodeError> {
        self.count_frame_bits();
        self.exponent_bits = self.count_exponent_bits();
        self.bit_alloc_masking()?;
        self.cbr_bit_allocation()
    }
}

/// Makes the exponents of one block and channel what the decoder will see (`encode_exponents_blk_ch`). `exp` holds the
/// exponents, `block` is where the block's 256 start, `base` the channel's first bin (the C pointer is `exp + base`, with `exp[-1]` valid for the
/// coupling channel).
fn encode_exponents_blk_ch(exp: &mut Tab<u8>, block: usize, base: usize, nb_exps: usize, strategy: u8, cpl: bool) {
    let cpl_i = isize::from(cpl);
    let nb_groups = (exponent_groups(cpl, strategy, nb_exps) * 3) as isize;
    // index relative to the C pointer
    let ix = |i: isize| (block as isize + base as isize + i) as usize;

    // for each group, compute the minimum exponent
    match strategy {
        EXP_D25 => {
            let mut k = 1 - cpl_i;
            for i in 1..=nb_groups {
                let mut exp_min = exp[ix(k)];
                if exp[ix(k + 1)] < exp_min {
                    exp_min = exp[ix(k + 1)];
                }
                exp[ix(i - cpl_i)] = exp_min;
                k += 2;
            }
        }
        EXP_D45 => {
            let mut k = 1 - cpl_i;
            for i in 1..=nb_groups {
                let mut exp_min = exp[ix(k)];
                for off in 1..4 {
                    if exp[ix(k + off)] < exp_min {
                        exp_min = exp[ix(k + off)];
                    }
                }
                exp[ix(i - cpl_i)] = exp_min;
                k += 4;
            }
        }
        _ => {}
    }

    // constraint for the DC exponent
    if !cpl && exp[ix(0)] > 15 {
        exp[ix(0)] = 15;
    }

    // decrease the delta between the groups to within 2 so that they can be differentially encoded
    for i in 1..=nb_groups {
        exp[ix(i)] = exp[ix(i)].min(exp[ix(i - 1)] + 2);
    }
    let mut i = nb_groups; // the C loop leaves i at nb_groups + 1 and decrements it once
    loop {
        i -= 1;
        if i < 0 {
            break;
        }
        exp[ix(i)] = exp[ix(i)].min(exp[ix(i + 1)] + 2);
    }

    if cpl {
        exp[ix(-1)] = exp[ix(0)] & !1;
    }

    // now these are the exponent values the decoder will see
    match strategy {
        EXP_D25 => {
            let mut k = nb_groups * 2 - cpl_i;
            for i in (1..=nb_groups).rev() {
                let exp1 = exp[ix(i - cpl_i)];
                exp[ix(k)] = exp1;
                k -= 1;
                exp[ix(k)] = exp1;
                k -= 1;
            }
        }
        EXP_D45 => {
            let mut k = nb_groups * 4 - cpl_i;
            for i in (1..=nb_groups).rev() {
                let v = exp[ix(i - cpl_i)];
                for off in 0..4 {
                    exp[ix(k - off)] = v;
                }
                k -= 4;
            }
        }
        _ => {}
    }
}

/// Symmetric quantization on `levels` levels (`sym_quant`).
fn sym_quant(c: i32, e: i32, levels: i32) -> i32 {
    ((levels.wrapping_mul(c) >> (24 - e)).wrapping_add(levels)) >> 1
}

/// Asymmetric quantization on 2^`qbits` levels (`asym_quant`).
fn asym_quant(c: i32, e: i32, qbits: i32) -> i32 {
    let mut c = (((c.wrapping_mul(1_i32.wrapping_shl(e as u32))) >> (24 - qbits)).wrapping_add(1)) >> 1;
    let m = 1 << (qbits - 1);
    if c >= m {
        c = m - 1;
    }
    c
}

impl Ac3Encoder {
    /// Quantizes the mantissas of one channel in one block into `qmant` (`quantize_mantissas_blk_ch`), keeping the
    /// open 3-, 5- and 11-level groups in `m`. A group's first mantissa collects the codes of the whole group, so the
    /// positions are `(channel, bin)` pairs.
    fn quantize_mantissas_blk_ch(&mut self, blk: usize, ch: usize, m: &mut MantGroups) {
        let nb = self.num_blocks;
        let at = coef_at(nb, ch, blk);
        let ref_at = coef_at(nb, ch, self.exp_ref_block[ch][blk]);
        for i in self.start_freq[ch]..self.blocks[blk].end_freq[ch] {
            let c = self.fixed_coef[at + i];
            let e = i32::from(self.exp[ref_at + i]);
            let b = self.bap_buffer[ref_at + i];
            let mut v: i32;
            // adds `add` to the first mantissa of an open group
            macro_rules! group_add {
                ($ptr:expr, $add:expr) => {
                    if let Some((pch, pi)) = $ptr {
                        let q = &mut self.blocks[blk].qmant[pch][pi];
                        *q = q.wrapping_add($add as u16);
                    }
                };
            }
            match b {
                0 => v = 0,
                1 => {
                    v = sym_quant(c, e, 3);
                    match m.mant1_cnt {
                        0 => {
                            m.qmant1 = Some((ch, i));
                            v *= 9;
                            m.mant1_cnt = 1;
                        }
                        1 => {
                            group_add!(m.qmant1, 3 * v);
                            m.mant1_cnt = 2;
                            v = 128;
                        }
                        _ => {
                            group_add!(m.qmant1, v);
                            m.mant1_cnt = 0;
                            v = 128;
                        }
                    }
                }
                2 => {
                    v = sym_quant(c, e, 5);
                    match m.mant2_cnt {
                        0 => {
                            m.qmant2 = Some((ch, i));
                            v *= 25;
                            m.mant2_cnt = 1;
                        }
                        1 => {
                            group_add!(m.qmant2, 5 * v);
                            m.mant2_cnt = 2;
                            v = 128;
                        }
                        _ => {
                            group_add!(m.qmant2, v);
                            m.mant2_cnt = 0;
                            v = 128;
                        }
                    }
                }
                3 => v = sym_quant(c, e, 7),
                4 => {
                    v = sym_quant(c, e, 11);
                    if m.mant4_cnt == 0 {
                        m.qmant4 = Some((ch, i));
                        v *= 11;
                        m.mant4_cnt = 1;
                    } else {
                        group_add!(m.qmant4, v);
                        m.mant4_cnt = 0;
                        v = 128;
                    }
                }
                5 => v = sym_quant(c, e, 15),
                14 => v = asym_quant(c, e, 14),
                15 => v = asym_quant(c, e, 16),
                _ => v = asym_quant(c, e, i32::from(b) - 1),
            }
            self.blocks[blk].qmant[ch][i] = v as u16;
        }
    }

    /// Quantizes the mantissas from the coefficients, exponents and bit allocation pointers
    /// (`ac3_quantize_mantissas`).
    fn quantize_mantissas(&mut self) {
        for blk in 0..self.num_blocks {
            let mut m = MantGroups::default();
            let mut got_cpl = !self.blocks[blk].cpl_in_use;
            let mut ch0 = 0;
            let mut ch = 1;
            while ch <= self.channels {
                if !got_cpl && ch > 1 && self.blocks[blk].channel_in_cpl[ch - 1] {
                    ch0 = ch - 1;
                    ch = CPL_CH;
                    got_cpl = true;
                }
                self.quantize_mantissas_blk_ch(blk, ch, &mut m);
                if ch == CPL_CH {
                    ch = ch0;
                }
                ch += 1;
            }
        }
    }

    /// Writes the frame header (`ac3_output_frame_header`).
    fn output_frame_header(&self, pb: &mut BitWriter) {
        if self.eac3 {
            self.output_eac3_frame_header(pb);
            return;
        }
        let opt = &self.metadata;
        let mode = self.channel_mode;
        pb.put(16, 0x0b77); // frame header
        pb.put(16, 0); // crc1: filled in later
        pb.put(2, self.bit_alloc.sr_code as u32);
        pb.put(
            6,
            (self.frame_size_code + (self.frame_size - self.frame_size_min) / 2) as u32,
        );
        pb.put(5, u32::from(self.bitstream_id));
        pb.put(3, u32::from(self.bitstream_mode));
        pb.put(3, u32::from(mode));
        if mode & 0x01 != 0 && mode != ChannelMode::Mono.code() {
            pb.put(2, self.center_mix_level as u32);
        }
        if mode & 0x04 != 0 {
            pb.put(2, self.surround_mix_level as u32);
        }
        if mode == ChannelMode::Stereo.code() {
            pb.put(2, opt.dolby_surround_mode as u32);
        }
        pb.put(1, u32::from(self.lfe_on));
        pb.put(5, opt.dialogue_level.unsigned_abs());
        pb.put(1, 0); // no compression control word
        pb.put(1, 0); // no lang code
        pb.put(1, u32::from(self.derived.audio_production_info));
        if self.derived.audio_production_info {
            pb.put(5, (opt.mixing_level - 80) as u32);
            pb.put(2, opt.room_type as u32);
        }
        pb.put(1, opt.copyright as u32);
        pb.put(1, opt.original as u32);
        if self.bitstream_id == 6 {
            // alternate bit stream syntax
            pb.put(1, u32::from(self.derived.extended_bsi_1));
            if self.derived.extended_bsi_1 {
                pb.put(2, opt.preferred_stereo_downmix as u32);
                pb.put(3, self.ltrt_center_mix_level as u32);
                pb.put(3, self.ltrt_surround_mix_level as u32);
                pb.put(3, self.loro_center_mix_level as u32);
                pb.put(3, self.loro_surround_mix_level as u32);
            }
            pb.put(1, u32::from(self.derived.extended_bsi_2));
            if self.derived.extended_bsi_2 {
                pb.put(2, opt.dolby_surround_ex_mode as u32);
                pb.put(2, opt.dolby_headphone_mode as u32);
                pb.put(1, opt.ad_converter_type as u32);
                pb.put(9, 0); // xbsi2 and encinfo: reserved
            }
        } else {
            pb.put(1, 0); // no time code 1
            pb.put(1, 0); // no time code 2
        }
        pb.put(1, 0); // no additional bit stream info
    }

    /// Writes the E-AC-3 frame header: bit stream information and audio frame header (`eac3_output_frame_header`).
    fn output_eac3_frame_header(&self, pb: &mut BitWriter) {
        let opt = &self.metadata;
        let d = &self.derived;
        let mode = self.channel_mode;
        pb.put(16, 0x0b77); // sync word
        // BSI header
        pb.put(2, 0); // stream type = independent
        pb.put(3, 0); // substream id = 0
        pb.put(11, (self.frame_size / 2) as u32 - 1); // frame size
        pb.put(2, self.bit_alloc.sr_code as u32); // sample rate code
        pb.put(2, self.num_blks_code as u32); // number of blocks
        pb.put(3, u32::from(mode)); // audio coding mode
        pb.put(1, u32::from(self.lfe_on)); // LFE channel indicator
        pb.put(5, u32::from(self.bitstream_id)); // bitstream id (E-AC-3 = 16)
        pb.put(5, opt.dialogue_level.unsigned_abs()); // dialogue normalization level
        pb.put(1, 0); // no compression gain
        // mixing metadata
        pb.put(1, u32::from(d.eac3_mixing_metadata));
        if d.eac3_mixing_metadata {
            if mode > ChannelMode::Stereo.code() {
                pb.put(2, opt.preferred_stereo_downmix as u32);
            }
            if self.has_center {
                pb.put(3, self.ltrt_center_mix_level as u32);
                pb.put(3, self.loro_center_mix_level as u32);
            }
            if self.has_surround {
                pb.put(3, self.ltrt_surround_mix_level as u32);
                pb.put(3, self.loro_surround_mix_level as u32);
            }
            if self.lfe_on {
                pb.put(1, 0);
            }
            pb.put(1, 0); // no program scale
            pb.put(1, 0); // no ext program scale
            pb.put(2, 0); // no mixing parameters
            if mode < ChannelMode::Stereo.code() {
                pb.put(1, 0); // no pan info
            }
            pb.put(1, 0); // no frame mix config info
        }
        // info metadata
        pb.put(1, u32::from(d.eac3_info_metadata));
        if d.eac3_info_metadata {
            pb.put(3, u32::from(self.bitstream_mode));
            pb.put(1, opt.copyright as u32);
            pb.put(1, opt.original as u32);
            if mode == ChannelMode::Stereo.code() {
                pb.put(2, opt.dolby_surround_mode as u32);
                pb.put(2, opt.dolby_headphone_mode as u32);
            }
            if mode >= ChannelMode::TwoFrontTwoRear.code() {
                pb.put(2, opt.dolby_surround_ex_mode as u32);
            }
            pb.put(1, u32::from(d.audio_production_info));
            if d.audio_production_info {
                pb.put(5, (opt.mixing_level - 80) as u32);
                pb.put(2, opt.room_type as u32);
                pb.put(1, opt.ad_converter_type as u32);
            }
            pb.put(1, 0);
        }
        if self.num_blocks != 6 {
            pb.put(1, u32::from(self.frame_num % 6 == 0)); // converter sync flag
        }
        pb.put(1, 0); // no additional bit stream info

        // frame header
        if self.num_blocks == 6 {
            pb.put(1, u32::from(!self.use_frame_exp_strategy)); // exponent strategy syntax
            pb.put(1, 0); // aht enabled = no
        }
        pb.put(2, 0); // snr offset strategy = 1
        pb.put(1, 0); // transient pre-noise processing enabled = no
        pb.put(1, 0); // block switch syntax enabled = no
        pb.put(1, 0); // dither flag syntax enabled = no
        pb.put(1, 0); // bit allocation model syntax enabled = no
        pb.put(1, 0); // fast gain codes enabled = no
        pb.put(1, 0); // dba syntax enabled = no
        pb.put(1, 0); // skip field syntax enabled = no
        pb.put(1, 0); // spx enabled = no
        // coupling strategy use flags
        if mode > ChannelMode::Mono.code() {
            pb.put(1, u32::from(self.blocks[0].cpl_in_use));
            for blk in 1..self.num_blocks {
                let block = &self.blocks[blk];
                pb.put(1, u32::from(block.new_cpl_strategy));
                if block.new_cpl_strategy {
                    pb.put(1, u32::from(block.cpl_in_use));
                }
            }
        }
        // exponent strategy
        if self.use_frame_exp_strategy {
            for ch in usize::from(!self.cpl_on)..=self.fbw_channels {
                pb.put(5, u32::from(self.frame_exp_strategy[ch]));
            }
        } else {
            for blk in 0..self.num_blocks {
                for ch in usize::from(!self.blocks[blk].cpl_in_use)..=self.fbw_channels {
                    pb.put(2, u32::from(self.exp_strategy[ch][blk]));
                }
            }
        }
        if self.lfe_on {
            for blk in 0..self.num_blocks {
                pb.put(1, u32::from(self.exp_strategy[self.lfe_channel][blk]));
            }
        }
        // E-AC-3 to AC-3 converter exponent strategy (not optional when there are six blocks)
        if self.num_blocks != 6 {
            pb.put(1, 0);
        } else {
            for ch in 1..=self.fbw_channels {
                if self.use_frame_exp_strategy {
                    pb.put(5, u32::from(self.frame_exp_strategy[ch]));
                } else {
                    pb.put(5, 0);
                }
            }
        }
        // snr offsets
        pb.put(6, self.coarse_snr_offset as u32);
        pb.put(4, self.fine_snr_offset[1] as u32);
        // block start info
        if self.num_blocks > 1 {
            pb.put(1, 0);
        }
    }

    /// Writes one audio block (`output_audio_block`).
    fn output_audio_block(&self, pb: &mut BitWriter, blk: usize) {
        let nb = self.num_blocks;
        let block = &self.blocks[blk];
        let fbw = self.fbw_channels;

        let eac3 = self.eac3;
        // block switching and dither flags
        if !eac3 {
            for _ in 0..fbw {
                pb.put(1, 0);
            }
            for _ in 0..fbw {
                pb.put(1, 1);
            }
        }
        // dynamic range codes
        pb.put(1, 0);

        // spectral extension
        if eac3 {
            pb.put(1, 0);
        }

        // channel coupling
        if !eac3 {
            pb.put(1, u32::from(block.new_cpl_strategy));
        }
        if block.new_cpl_strategy {
            if !eac3 {
                pb.put(1, u32::from(block.cpl_in_use));
            }
            if block.cpl_in_use {
                if eac3 {
                    pb.put(1, 0); // enhanced coupling
                }
                if !eac3 || self.channel_mode != ChannelMode::Stereo.code() {
                    for ch in 1..=fbw {
                        pb.put(1, u32::from(block.channel_in_cpl[ch]));
                    }
                }
                if self.channel_mode == ChannelMode::Stereo.code() {
                    pb.put(1, 0); // phase flags in use
                }
                let start_sub = (self.start_freq[CPL_CH] - 37) / 12;
                let end_sub = (self.cpl_end_freq - 37) / 12;
                pb.put(4, start_sub as u32);
                pb.put(4, (end_sub - 3) as u32);
                // coupling band structure
                if eac3 {
                    pb.put(1, 0); // use the default
                } else {
                    for bnd in start_sub + 1..end_sub {
                        pb.put(1, u32::from(at(&EAC3_DEFAULT_CPL_BAND_STRUCT, bnd)));
                    }
                }
            }
        }

        // coupling coordinates
        if block.cpl_in_use {
            for ch in 1..=fbw {
                if block.channel_in_cpl[ch] {
                    if !eac3 || block.new_cpl_coords[ch] != 2 {
                        pb.put(1, u32::from(block.new_cpl_coords[ch]));
                    }
                    if block.new_cpl_coords[ch] != 0 {
                        pb.put(2, u32::from(block.cpl_master_exp[ch]));
                        for bnd in 0..self.num_cpl_bands {
                            pb.put(4, u32::from(block.cpl_coord_exp[ch][bnd]));
                            pb.put(4, u32::from(block.cpl_coord_mant[ch][bnd]));
                        }
                    }
                }
            }
        }

        // stereo rematrixing
        if self.channel_mode == ChannelMode::Stereo.code() {
            if !eac3 || blk > 0 {
                pb.put(1, u32::from(block.new_rematrixing_strategy));
            }
            if block.new_rematrixing_strategy {
                for bnd in 0..block.num_rematrixing_bands {
                    pb.put(1, u32::from(block.rematrixing_flags[bnd]));
                }
            }
        }

        // exponent strategy
        if !eac3 {
            for ch in usize::from(!block.cpl_in_use)..=fbw {
                pb.put(2, u32::from(self.exp_strategy[ch][blk]));
            }
            if self.lfe_on {
                pb.put(1, u32::from(self.exp_strategy[self.lfe_channel][blk]));
            }
        }

        // bandwidth
        for ch in 1..=fbw {
            if self.exp_strategy[ch][blk] != EXP_REUSE && !block.channel_in_cpl[ch] {
                pb.put(6, self.bandwidth_code as u32);
            }
        }

        // exponents
        for ch in usize::from(!block.cpl_in_use)..=self.channels {
            let cpl = ch == CPL_CH;
            let strategy = self.exp_strategy[ch][blk];
            if strategy == EXP_REUSE {
                continue;
            }
            // DC exponent
            pb.put(4, u32::from(block.grouped_exp[ch][0] >> u8::from(cpl)));
            // exponent groups
            let nb_groups = exponent_groups(cpl, strategy, block.end_freq[ch] - self.start_freq[ch]);
            for i in 1..=nb_groups {
                pb.put(7, u32::from(block.grouped_exp[ch][i]));
            }
            // gain range info
            if !(self.lfe_on && ch == self.lfe_channel) && !cpl {
                pb.put(2, 0);
            }
        }

        // bit allocation info
        if !eac3 {
            let baie = blk == 0;
            pb.put(1, u32::from(baie));
            if baie {
                pb.put(2, self.slow_decay_code);
                pb.put(2, self.fast_decay_code);
                pb.put(2, self.slow_gain_code);
                pb.put(2, self.db_per_bit_code);
                pb.put(3, self.floor_code);
            }
        }

        // snr offset
        if !eac3 {
            pb.put(1, u32::from(block.new_snr_offsets));
            if block.new_snr_offsets {
                pb.put(6, self.coarse_snr_offset as u32);
                for ch in usize::from(!block.cpl_in_use)..=self.channels {
                    pb.put(4, self.fine_snr_offset[ch] as u32);
                    pb.put(3, self.fast_gain_code[ch] as u32);
                }
            }
        } else {
            pb.put(1, 0); // no converter snr offset
        }

        // coupling leak
        if block.cpl_in_use {
            if !eac3 || block.new_cpl_leak != 2 {
                pb.put(1, u32::from(block.new_cpl_leak));
            }
            if block.new_cpl_leak != 0 {
                pb.put(3, self.bit_alloc.cpl_fast_leak as u32);
                pb.put(3, self.bit_alloc.cpl_slow_leak as u32);
            }
        }

        if !eac3 {
            pb.put(1, 0); // no delta bit allocation
            pb.put(1, 0); // no data to skip
        }

        // mantissas
        let mut got_cpl = !block.cpl_in_use;
        let mut ch0 = 0;
        let mut ch = 1;
        while ch <= self.channels {
            if !got_cpl && ch > 1 && block.channel_in_cpl[ch - 1] {
                ch0 = ch - 1;
                ch = CPL_CH;
                got_cpl = true;
            }
            let ref_at = coef_at(nb, ch, self.exp_ref_block[ch][blk]);
            for i in self.start_freq[ch]..block.end_freq[ch] {
                let q = u32::from(block.qmant[ch][i]);
                let b = self.bap_buffer[ref_at + i];
                match b {
                    0 => {}
                    1 => {
                        if q != 128 {
                            pb.put(5, q);
                        }
                    }
                    2 | 4 => {
                        if q != 128 {
                            pb.put(7, q);
                        }
                    }
                    3 => pb.put_signed(3, q as i32),
                    14 => pb.put_signed(14, q as i32),
                    15 => pb.put_signed(16, q as i32),
                    _ => pb.put_signed(u32::from(b) - 1, q as i32),
                }
            }
            if ch == CPL_CH {
                ch = ch0;
            }
            ch += 1;
        }
    }

    /// Writes the frame (`ac3_output_frame` and `output_frame_end`): header, blocks, zero padding and both CRCs.
    fn output_frame(&self) -> Vec<u8> {
        let mut pb = BitWriter::new();
        self.output_frame_header(&mut pb);
        for blk in 0..self.num_blocks {
            self.output_audio_block(&mut pb, blk);
        }
        // fill the end of the frame with zeros and compute the two CRCs
        let frame_size = self.frame_size;
        let frame_size_58 = ((frame_size >> 2) + (frame_size >> 4)) << 1;
        let mut frame = Tab::new(0_u8, frame_size);
        frame.write_at(0, &pb.bytes);
        let mut crc2;
        if self.eac3 {
            // the one CRC covers the frame after the sync word
            crc2 = crc16(&frame[2..frame_size - 4 + 2]);
        } else {
            // crc1 is at the beginning of the data: multiply the CRC of the first 5/8 by the inverse of the
            // polynomial power of the remainder
            let crc1 = u32::from(crc16(&frame[4..frame_size_58]));
            let crc_inv = self.crc_inv[usize::from(frame_size > self.frame_size_min)];
            let crc1 = mul_poly(crc_inv, crc1, CRC16_POLY);
            frame.write_at(2, &(crc1 as u16).to_be_bytes());
            crc2 = crc16(&frame[frame_size_58..frame_size - 2]);
        }
        // ensure crc2 does not match the sync word by flipping the crcrsv bit if needed; the generator polynomial is
        // x^16 + x^15 + x^2 + 1, so xor'ing with 0x18005 does not change the CRC
        if crc2 == 0x0B77 {
            frame[frame_size - 3] ^= 1;
            crc2 ^= 0x8005;
        }
        frame.write_at(frame_size - 2, &crc2.to_be_bytes());
        frame.items
    }
}
