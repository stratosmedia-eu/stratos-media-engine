// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2016 foo86
// Copyright (C) 2004 Gildas Bazin
// Copyright (C) 2004 Benjamin Zores
// Copyright (C) 2006 Benjamin Larsson
// Copyright (C) 2007 Konstantin Shishkov
// Copyright (C) 2017 Daniil Cherednik
// Copyright (c) Stratos Contributors. Modified: ported to Rust (core substream, float output; no extensions), 2026-11-06.
// Derived from: ffmpeg/libavcodec/dca_core.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca_core.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dcadec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dcaadpcm.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dcamath.h @ 1041abdc962f
//! The DTS core decoder (`ff_dca_core_parse`, `ff_dca_core_filter_frame` with the float filter): the core substream
//! of a frame is parsed into subband samples and synthesised to float PCM. Frames that need an extension (XCH, XXCH,
//! X96, XBR, XLL, LBR), a sample rate above 48 kHz or a bit stream layout other than big-endian 16-bit words are
//! refused as unsupported instead of being decoded without their extension.

use super::arr::Arr;
use super::bits::Bits;
use super::dsp::{self, ChannelHistory};
use super::store::{BANDS, CHANNELS, HISTORY, Store};
use super::tables::{
    ADPCM_VB, BIT_RATES, CHANNELS as AUDIO_MODE_CHANNELS, FIR_32BANDS_NONPERFECT, FIR_32BANDS_PERFECT, HIGH_FREQ_VQ,
    JOINT_SCALE_FACTORS, LFE_FIR_64, LFE_FIR_128, LOSSLESS_QUANT, LOSSY_QUANT, QUANT_INDEX_GROUP_SIZE,
    QUANT_INDEX_SEL_NBITS, QUANT_LEVELS, SCALE_FACTOR_ADJ, SCALE_FACTOR_QUANT6, SCALE_FACTOR_QUANT7,
};
use super::vlc::{CODE_BOOKS, Vlc, VlcSet};
use super::{DcaError, Features};
use crate::tx::Mdct;

/// `DCA_SYNCWORD_CORE_BE`.
pub(crate) const SYNCWORD_CORE_BE: u32 = 0x7FFE_8001;
/// `DCA_SYNCWORD_SUBSTREAM`.
pub(crate) const SYNCWORD_SUBSTREAM: u32 = 0x6458_2025;
/// `MIN_PACKET_SIZE`.
const MIN_PACKET_SIZE: usize = 16;
/// `MAX_PACKET_SIZE`.
const MAX_PACKET_SIZE: usize = 0x0010_4000;
/// `DCA_SUBBAND_SAMPLES`: subband samples per subsubframe.
const SUBBAND_SAMPLES: usize = 8;
/// `DCA_PCMBLOCK_SAMPLES`.
const PCMBLOCK_SAMPLES: usize = 32;
/// `DCA_LFE_HISTORY`.
const LFE_HISTORY: usize = 8;
/// `DCA_ABITS_MAX`.
const ABITS_MAX: i32 = 26;
/// `DCA_SUBFRAMES`.
const SUBFRAMES: usize = 16;
/// `DCA_SPEAKER_COUNT`.
const SPEAKER_COUNT: usize = 32;
/// `DCA_AMODE_COUNT`.
const AMODE_COUNT: usize = 10;

/// `ff_dca_sample_rates` (`dca_sample_rate_tab.h`).
const SAMPLE_RATES: [u32; 16] = [
    0, 8000, 16000, 32000, 0, 0, 11025, 22050, 44100, 0, 0, 12000, 24000, 48000, 96000, 192000,
];
/// `ff_dca_bits_per_sample`.
const BITS_PER_SAMPLE: [u32; 8] = [16, 16, 20, 20, 0, 24, 24, 0];

// `enum DCASpeaker`.
const SPEAKER_C: i8 = 0;
const SPEAKER_L: i8 = 1;
const SPEAKER_R: i8 = 2;
const SPEAKER_LS: i8 = 3;
const SPEAKER_RS: i8 = 4;
const SPEAKER_LFE1: usize = 5;
const SPEAKER_CS: i8 = 6;

// `DCA_SPEAKER_LAYOUT_*` as masks of `enum DCASpeaker`.
const LAYOUT_MONO: u32 = 1 << SPEAKER_C;
const LAYOUT_STEREO: u32 = (1 << SPEAKER_L) | (1 << SPEAKER_R);
const LAYOUT_3_0: u32 = LAYOUT_STEREO | LAYOUT_MONO;
const LAYOUT_2_1: u32 = LAYOUT_STEREO | (1 << SPEAKER_CS);
const LAYOUT_3_1: u32 = LAYOUT_3_0 | (1 << SPEAKER_CS);
const LAYOUT_2_2: u32 = LAYOUT_STEREO | (1 << SPEAKER_LS) | (1 << SPEAKER_RS);
const LAYOUT_5POINT0: u32 = LAYOUT_3_0 | (1 << SPEAKER_LS) | (1 << SPEAKER_RS);
const MASK_LFE1: u32 = 1 << SPEAKER_LFE1;

/// `prm_ch_to_spkr_map`.
const PRM_CH_TO_SPKR: [[i8; 5]; AMODE_COUNT] = [
    [SPEAKER_C, -1, -1, -1, -1],
    [SPEAKER_L, SPEAKER_R, -1, -1, -1],
    [SPEAKER_L, SPEAKER_R, -1, -1, -1],
    [SPEAKER_L, SPEAKER_R, -1, -1, -1],
    [SPEAKER_L, SPEAKER_R, -1, -1, -1],
    [SPEAKER_C, SPEAKER_L, SPEAKER_R, -1, -1],
    [SPEAKER_L, SPEAKER_R, SPEAKER_CS, -1, -1],
    [SPEAKER_C, SPEAKER_L, SPEAKER_R, SPEAKER_CS, -1],
    [SPEAKER_L, SPEAKER_R, SPEAKER_LS, SPEAKER_RS, -1],
    [SPEAKER_C, SPEAKER_L, SPEAKER_R, SPEAKER_LS, SPEAKER_RS],
];
/// `audio_mode_ch_mask`.
const AUDIO_MODE_MASK: [u32; AMODE_COUNT] = [
    LAYOUT_MONO,
    LAYOUT_STEREO,
    LAYOUT_STEREO,
    LAYOUT_STEREO,
    LAYOUT_STEREO,
    LAYOUT_3_0,
    LAYOUT_2_1,
    LAYOUT_3_1,
    LAYOUT_2_2,
    LAYOUT_5POINT0,
];
/// `dca2wav_norm`: the `AV_CH_*` bit number of each speaker (`ff_dca_set_channel_layout`).
const DCA2WAV: [u8; 28] = [
    2, 0, 1, 9, 10, 3, 8, 4, 5, 9, 10, 6, 7, 12, 13, 14, 3, 6, 7, 11, 12, 14, 16, 15, 17, 8, 4, 5,
];
/// `block_code_nbits`.
const BLOCK_CODE_NBITS: [u32; 7] = [7, 10, 12, 13, 15, 17, 19];

/// `DCA_AMODE_STEREO_SUMDIFF`.
const AMODE_STEREO_SUMDIFF: usize = 3;
/// `DCA_AMODE_STEREO_TOTAL`.
const AMODE_STEREO_TOTAL: usize = 4;
/// `DCA_AMODE_2F2R`.
const AMODE_2F2R: usize = 8;

/// `clip23` (`av_clip_intp2(a, 23)`).
fn clip23(a: i32) -> i32 {
    a.clamp(-(1 << 23), (1 << 23) - 1)
}

/// `norm__`: rounds `a >> bits`; a non-positive `bits` only truncates to 32 bits.
fn norm(a: i64, bits: i32) -> i32 {
    if bits > 0 {
        ((a.wrapping_add(1i64 << (bits - 1))) >> bits) as i32
    } else {
        a as i32
    }
}

/// `ff_dca_core_dequantize` into `out[k] = clip23(..)` for the samples of one subband.
fn dequantize(input: &[i32; SUBBAND_SAMPLES], step_size: i32, scale: i32) -> [i32; SUBBAND_SAMPLES] {
    let mut step_scale = i64::from(step_size) * i64::from(scale);
    let mut shift = 0;
    if step_scale > (1 << 23) {
        shift = (63 - (step_scale >> 23).leading_zeros() as i32) + 1;
        step_scale >>= shift;
    }
    let mut out = [0; SUBBAND_SAMPLES];
    for (slot, &value) in out.iter_mut().zip(input) {
        *slot = clip23(norm(i64::from(value).wrapping_mul(step_scale), 22 - shift));
    }
    out
}

/// `ff_dcaadpcm_predict`: the prediction for the sample after `history` (the four samples before it, oldest first).
fn adpcm_predict(pred_id: usize, history: [i32; HISTORY]) -> i32 {
    let coefficients = ADPCM_VB.get(pred_id).copied().unwrap_or([0; 4]);
    let mut pred: i64 = 0;
    for (i, &coefficient) in coefficients.iter().enumerate() {
        let sample = history.get(HISTORY - 1 - i).copied().unwrap_or(0);
        pred = pred.wrapping_add(i64::from(sample) * i64::from(coefficient));
    }
    clip23(norm(pred, 13))
}

fn invalid(reason: &'static str) -> DcaError {
    DcaError::new(reason)
}

/// One decoded frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// Planar float samples in FFmpeg's channel order (`AV_CH_*` order of the layout).
    pub planes: Vec<Vec<f32>>,
    /// The speaker mask of the planes in `AV_CH_*` bits.
    pub channel_layout: u64,
    /// Samples per channel.
    pub samples_per_channel: usize,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// The transmission bit rate the header names (0 for open, variable and lossless).
    pub bit_rate: u32,
    /// The stream is Lt/Rt encoded (`DCA_AMODE_STEREO_TOTAL`, FFmpeg's matrix encoding "Dolby").
    pub matrix_encoding_dolby: bool,
    /// The coding tools this frame used.
    pub features: Features,
}

/// The persistent state of the core decoder (`DCACoreDecoder`).
#[derive(Debug)]
pub(crate) struct Core {
    // Bit stream header.
    crc_present: bool,
    npcmblocks: usize,
    frame_size: usize,
    audio_mode: usize,
    sample_rate: u32,
    bit_rate: u32,
    drc_present: bool,
    sync_ssf: bool,
    lfe_present: u32,
    predictor_history: bool,
    filter_perfect: bool,
    sumdiff_front: bool,
    sumdiff_surround: bool,
    // Primary audio coding header.
    nsubframes: usize,
    nchannels: usize,
    ch_mask: u32,
    nsubbands: Arr<i32, CHANNELS>,
    subband_vq_start: Arr<i32, CHANNELS>,
    joint_intensity_index: Arr<i32, CHANNELS>,
    transition_mode_sel: Arr<i32, CHANNELS>,
    scale_factor_sel: Arr<i32, CHANNELS>,
    bit_allocation_sel: Arr<i32, CHANNELS>,
    quant_index_sel: Arr<Arr<i32, CODE_BOOKS>, CHANNELS>,
    scale_factor_adj: Arr<Arr<i32, CODE_BOOKS>, CHANNELS>,
    // Primary audio coding side information.
    nsubsubframes: Arr<i32, SUBFRAMES>,
    prediction_mode: Arr<Arr<i32, 64>, CHANNELS>,
    prediction_vq_index: Arr<Arr<i32, 64>, CHANNELS>,
    bit_allocation: Arr<Arr<i32, 64>, CHANNELS>,
    transition_mode: Arr<Arr<Arr<i32, BANDS>, CHANNELS>, SUBFRAMES>,
    scale_factors: Arr<Arr<Arr<i32, 2>, BANDS>, CHANNELS>,
    joint_scale_sel: Arr<i32, CHANNELS>,
    joint_scale_factors: Arr<Arr<i32, 64>, CHANNELS>,
    // Sample buffers and filter state.
    store: Option<Store>,
    lfe_samples: Vec<i32>,
    history: Vec<ChannelHistory>,
    imdct: Mdct<f32>,
    features: Features,
}

impl Core {
    pub(crate) fn new() -> Result<Self, DcaError> {
        Ok(Self {
            crc_present: false,
            npcmblocks: 0,
            frame_size: 0,
            audio_mode: 0,
            sample_rate: 0,
            bit_rate: 0,
            drc_present: false,
            sync_ssf: false,
            lfe_present: 0,
            predictor_history: false,
            filter_perfect: false,
            sumdiff_front: false,
            sumdiff_surround: false,
            nsubframes: 0,
            nchannels: 0,
            ch_mask: 0,
            nsubbands: Arr::new(0),
            subband_vq_start: Arr::new(0),
            joint_intensity_index: Arr::new(0),
            transition_mode_sel: Arr::new(0),
            scale_factor_sel: Arr::new(0),
            bit_allocation_sel: Arr::new(0),
            quant_index_sel: Arr::new(Arr::new(0)),
            scale_factor_adj: Arr::new(Arr::new(0)),
            nsubsubframes: Arr::new(0),
            prediction_mode: Arr::new(Arr::new(0)),
            prediction_vq_index: Arr::new(Arr::new(0)),
            bit_allocation: Arr::new(Arr::new(0)),
            transition_mode: Arr::new(Arr::new(Arr::new(0))),
            scale_factors: Arr::new(Arr::new(Arr::new(0))),
            joint_scale_sel: Arr::new(0),
            joint_scale_factors: Arr::new(Arr::new(0)),
            store: None,
            lfe_samples: Vec::new(),
            history: vec![ChannelHistory::default(); CHANNELS],
            imdct: dsp::imdct32()?,
            features: Features::empty(),
        })
    }

    /// `dcadec_flush`: forgets the history of earlier frames.
    pub(crate) fn flush(&mut self) {
        if let Some(store) = self.store.as_mut() {
            store.erase_history();
        }
        if let Some(head) = self.lfe_samples.get_mut(..LFE_HISTORY) {
            head.fill(0);
        }
        for history in &mut self.history {
            history.clear();
        }
    }

    /// `dcadec_decode_frame` for a packet that holds one core frame.
    pub(crate) fn decode(&mut self, input: &[u8]) -> Result<Frame, DcaError> {
        if input.len() < MIN_PACKET_SIZE || input.len() > MAX_PACKET_SIZE {
            return Err(invalid("a packet of an invalid size"));
        }
        let mut bits = Bits::new(input);
        if bits.peek32() != SYNCWORD_CORE_BE {
            return Err(invalid("a DTS bit stream that is not big-endian 16-bit words"));
        }
        self.features = Features::empty();
        self.parse_frame_header(&mut bits)?;
        self.alloc_sample_buffer()?;
        self.parse_frame_data(&mut bits)?;
        // The extension sub-stream follows the core frame on a four-byte boundary.
        let aligned = self.frame_size.div_ceil(4) * 4;
        if let Some(rest) = input.get(aligned..).filter(|rest| rest.len() > 4) {
            let word = rest
                .get(..4)
                .and_then(|w| <[u8; 4]>::try_from(w).ok())
                .map_or(0, u32::from_be_bytes);
            if word == SYNCWORD_SUBSTREAM {
                return Err(invalid("a DTS extension sub-stream"));
            }
        }
        self.filter_float()
    }

    // 5.3.1 - Bit stream header (`ff_dca_parse_core_frame_header`, `parse_frame_header`)
    fn parse_frame_header(&mut self, gb: &mut Bits<'_>) -> Result<(), DcaError> {
        if gb.get(32) != SYNCWORD_CORE_BE {
            return Err(invalid("no core sync word"));
        }
        let _normal_frame = gb.flag();
        if gb.get(5) + 1 != PCMBLOCK_SAMPLES as u32 {
            return Err(invalid("deficit samples"));
        }
        self.crc_present = gb.flag();
        self.npcmblocks = gb.get(7) as usize + 1;
        if self.npcmblocks & (SUBBAND_SAMPLES - 1) != 0 {
            return Err(invalid("an unsupported number of PCM sample blocks"));
        }
        self.frame_size = gb.get(14) as usize + 1;
        if self.frame_size < 96 {
            return Err(invalid("an invalid core frame size"));
        }
        let audio_mode = gb.get(6) as usize;
        if audio_mode >= AMODE_COUNT {
            return Err(invalid("an unsupported audio channel arrangement"));
        }
        self.audio_mode = audio_mode;
        let sr_code = gb.get(4) as usize;
        self.sample_rate = SAMPLE_RATES.get(sr_code).copied().unwrap_or(0);
        if self.sample_rate == 0 {
            return Err(invalid("an invalid core sampling frequency"));
        }
        let br_code = gb.get(5) as usize;
        self.bit_rate = BIT_RATES.get(br_code).copied().unwrap_or(0);
        if gb.flag() {
            return Err(invalid("a reserved bit set"));
        }
        self.drc_present = gb.flag();
        let _ts_present = gb.flag();
        let _aux_present = gb.flag();
        let _hdcd_master = gb.flag();
        let _ext_audio_type = gb.get(3);
        let ext_audio_present = gb.flag();
        self.sync_ssf = gb.flag();
        self.lfe_present = gb.get(2);
        if self.lfe_present == 3 {
            return Err(invalid("an invalid low frequency effects flag"));
        }
        self.predictor_history = gb.flag();
        if self.crc_present {
            gb.skip(16);
        }
        self.filter_perfect = gb.flag();
        let _encoder_rev = gb.get(4);
        let _copy_hist = gb.get(2);
        let pcmr_code = gb.get(3) as usize;
        if BITS_PER_SAMPLE.get(pcmr_code).copied().unwrap_or(0) == 0 {
            return Err(invalid("an invalid source PCM resolution"));
        }
        self.sumdiff_front = gb.flag();
        self.sumdiff_surround = gb.flag();
        let _dn_code = gb.get(4);

        // What this port does not decode: the engine refuses these instead of dropping the extension.
        if ext_audio_present {
            return Err(invalid("a core with an extension (XCH, XXCH, X96)"));
        }
        if self.sample_rate > 48000 {
            return Err(invalid("a core sampling frequency above 48 kHz"));
        }
        if self.bit_rate == 3 {
            return Err(invalid("a lossless core"));
        }
        Ok(())
    }

    /// `alloc_sample_buffer`.
    fn alloc_sample_buffer(&mut self) -> Result<(), DcaError> {
        let nlfesamples = LFE_HISTORY + self.npcmblocks / 2;
        match &self.store {
            None => {
                self.store = Some(Store::new(self.npcmblocks));
                self.lfe_samples = vec![0; nlfesamples];
            }
            Some(store) if store.stride() != HISTORY + self.npcmblocks => {
                // FFmpeg keeps the old buffer layout when the frame size changes; the engine does not follow that.
                return Err(invalid("a frame size that changes"));
            }
            Some(_) => {}
        }
        if !self.predictor_history {
            if let Some(store) = self.store.as_mut() {
                store.erase_history();
            }
        }
        Ok(())
    }

    // 5.3.2 - Primary audio coding header (`parse_coding_header` with HEADER_CORE)
    fn parse_coding_header(&mut self, gb: &mut Bits<'_>) -> Result<(), DcaError> {
        if gb.bits_left() < 0 {
            return Err(invalid("a truncated frame"));
        }
        self.nsubframes = gb.get(4) as usize + 1;
        self.nchannels = gb.get(3) as usize + 1;
        let expected = AUDIO_MODE_CHANNELS.get(self.audio_mode).copied().unwrap_or(0);
        if self.nchannels != usize::from(expected) {
            return Err(invalid("a channel count that disagrees with the arrangement"));
        }
        self.ch_mask = AUDIO_MODE_MASK.get(self.audio_mode).copied().unwrap_or(0);
        if self.lfe_present != 0 {
            self.ch_mask |= MASK_LFE1;
        }
        let nchannels = self.nchannels;
        for ch in 0..nchannels {
            self.nsubbands[ch] = gb.get(5) as i32 + 2;
            if self.nsubbands[ch] > BANDS as i32 {
                return Err(invalid("an invalid subband activity count"));
            }
        }
        for ch in 0..nchannels {
            self.subband_vq_start[ch] = gb.get(5) as i32 + 1;
        }
        for ch in 0..nchannels {
            let n = gb.get(3) as i32;
            if n > nchannels as i32 {
                return Err(invalid("an invalid joint intensity coding index"));
            }
            self.joint_intensity_index[ch] = n;
        }
        for ch in 0..nchannels {
            self.transition_mode_sel[ch] = gb.get(2) as i32;
        }
        for ch in 0..nchannels {
            self.scale_factor_sel[ch] = gb.get(3) as i32;
            if self.scale_factor_sel[ch] == 7 {
                return Err(invalid("an invalid scale factor code book"));
            }
        }
        for ch in 0..nchannels {
            self.bit_allocation_sel[ch] = gb.get(3) as i32;
            if self.bit_allocation_sel[ch] == 7 {
                return Err(invalid("an invalid bit allocation quantizer select"));
            }
        }
        for n in 0..CODE_BOOKS {
            let width = u32::from(QUANT_INDEX_SEL_NBITS.get(n).copied().unwrap_or(0));
            for ch in 0..nchannels {
                self.quant_index_sel[ch][n] = gb.get(width) as i32;
            }
        }
        for n in 0..CODE_BOOKS {
            let group = i32::from(QUANT_INDEX_GROUP_SIZE.get(n).copied().unwrap_or(0));
            for ch in 0..nchannels {
                if self.quant_index_sel[ch][n] < group {
                    let index = gb.get(2) as usize;
                    self.scale_factor_adj[ch][n] = SCALE_FACTOR_ADJ.get(index).copied().unwrap_or(0) as i32;
                }
            }
        }
        // Audio header CRC check word.
        if self.crc_present {
            gb.skip(16);
        }
        Ok(())
    }

    /// `parse_scale`: one scale factor, updating the running index.
    fn parse_scale(gb: &mut Bits<'_>, vlcs: &VlcSet, scale_index: &mut i32, sel: i32) -> Result<i32, DcaError> {
        let table: &[u32] = if sel > 5 {
            &SCALE_FACTOR_QUANT7
        } else {
            &SCALE_FACTOR_QUANT6
        };
        // If a Huffman code was used, the difference of scales was encoded.
        if sel < 5 {
            let vlc = vlcs
                .scale_factor
                .get(sel as usize)
                .ok_or(invalid("a scale factor table"))?;
            let delta = vlc
                .decode(gb)
                .ok_or(invalid("a scale factor code that matches nothing"))?;
            *scale_index = scale_index.wrapping_add(delta);
        } else {
            *scale_index = gb.get(sel as u32 + 1) as i32;
        }
        let index = usize::try_from(*scale_index).map_err(|_| invalid("an invalid scale factor index"))?;
        let value = table.get(index).ok_or(invalid("an invalid scale factor index"))?;
        Ok(*value as i32)
    }

    /// `parse_joint_scale`.
    fn parse_joint_scale(gb: &mut Bits<'_>, vlcs: &VlcSet, sel: i32) -> Result<i32, DcaError> {
        // Absolute value was encoded even when a Huffman code was used.
        let scale_index = if sel < 5 {
            let vlc = vlcs
                .scale_factor
                .get(sel as usize)
                .ok_or(invalid("a scale factor table"))?;
            vlc.decode(gb)
                .ok_or(invalid("a joint scale factor code that matches nothing"))?
        } else {
            gb.get(sel as u32 + 1) as i32
        };
        let index = usize::try_from(scale_index.wrapping_add(64))
            .map_err(|_| invalid("an invalid joint scale factor index"))?;
        let value = JOINT_SCALE_FACTORS
            .get(index)
            .ok_or(invalid("an invalid joint scale factor index"))?;
        Ok(*value as i32)
    }

    // 5.4.1 - Primary audio coding side information (`parse_subframe_header`)
    fn parse_subframe_header(&mut self, gb: &mut Bits<'_>, sf: usize, vlcs: &VlcSet) -> Result<(), DcaError> {
        if gb.bits_left() < 0 {
            return Err(invalid("a truncated frame"));
        }
        self.nsubsubframes[sf] = gb.get(2) as i32 + 1;
        // Partial subsubframe sample count.
        gb.skip(3);
        let nchannels = self.nchannels;

        for ch in 0..nchannels {
            for band in 0..self.nsubbands[ch] as usize {
                self.prediction_mode[ch][band] = i32::from(gb.flag());
            }
        }
        for ch in 0..nchannels {
            for band in 0..self.nsubbands[ch] as usize {
                if self.prediction_mode[ch][band] != 0 {
                    self.prediction_vq_index[ch][band] = gb.get(12) as i32;
                    self.features.insert(Features::ADPCM);
                }
            }
        }
        for ch in 0..nchannels {
            let sel = self.bit_allocation_sel[ch];
            for band in 0..self.subband_vq_start[ch] as usize {
                let abits = if sel < 5 {
                    let vlc = vlcs
                        .bit_allocation
                        .get(sel as usize)
                        .ok_or(invalid("a bit allocation table"))?;
                    vlc.decode(gb)
                        .ok_or(invalid("a bit allocation code that matches nothing"))?
                } else {
                    gb.get(sel as u32 - 1) as i32
                };
                if abits > ABITS_MAX {
                    return Err(invalid("an invalid bit allocation index"));
                }
                self.bit_allocation[ch][band] = abits;
            }
        }
        for ch in 0..nchannels {
            self.transition_mode[sf][ch].fill(0);
            if self.nsubsubframes[sf] > 1 {
                let sel = self.transition_mode_sel[ch] as usize;
                let vlc = vlcs
                    .transition_mode
                    .get(sel)
                    .ok_or(invalid("a transition mode table"))?;
                for band in 0..self.subband_vq_start[ch] as usize {
                    if self.bit_allocation[ch][band] != 0 {
                        let mode = vlc
                            .decode(gb)
                            .ok_or(invalid("a transition mode code that matches nothing"))?;
                        self.transition_mode[sf][ch][band] = mode;
                        if mode != 0 {
                            self.features.insert(Features::TRANSIENT);
                        }
                    }
                }
            }
        }
        for ch in 0..nchannels {
            let sel = self.scale_factor_sel[ch];
            let mut scale_index = 0;
            for band in 0..self.subband_vq_start[ch] as usize {
                if self.bit_allocation[ch][band] != 0 {
                    self.scale_factors[ch][band][0] = Self::parse_scale(gb, vlcs, &mut scale_index, sel)?;
                    if self.transition_mode[sf][ch][band] != 0 {
                        self.scale_factors[ch][band][1] = Self::parse_scale(gb, vlcs, &mut scale_index, sel)?;
                    }
                } else {
                    self.scale_factors[ch][band][0] = 0;
                }
            }
            for band in self.subband_vq_start[ch] as usize..self.nsubbands[ch] as usize {
                self.scale_factors[ch][band][0] = Self::parse_scale(gb, vlcs, &mut scale_index, sel)?;
            }
        }
        for ch in 0..nchannels {
            if self.joint_intensity_index[ch] != 0 {
                self.joint_scale_sel[ch] = gb.get(3) as i32;
                if self.joint_scale_sel[ch] == 7 {
                    return Err(invalid("an invalid joint scale factor code book"));
                }
            }
        }
        for ch in 0..nchannels {
            let src_ch = self.joint_intensity_index[ch] - 1;
            if src_ch >= 0 {
                let sel = self.joint_scale_sel[ch];
                for band in self.nsubbands[ch] as usize..self.nsubbands[src_ch as usize] as usize {
                    self.joint_scale_factors[ch][band] = Self::parse_joint_scale(gb, vlcs, sel)?;
                }
            }
        }
        // Dynamic range coefficient.
        if self.drc_present {
            gb.skip(8);
        }
        // Side information CRC check word.
        if self.crc_present {
            gb.skip(16);
        }
        Ok(())
    }

    /// `decode_blockcodes`: eight samples from two block codes; `false` when code bits are left over.
    fn decode_blockcodes(mut code1: u32, mut code2: u32, levels: u32, audio: &mut [i32; SUBBAND_SAMPLES]) -> bool {
        let offset = (levels as i32 - 1) / 2;
        for (n, slot) in audio.iter_mut().enumerate() {
            let code = if n < SUBBAND_SAMPLES / 2 {
                &mut code1
            } else {
                &mut code2
            };
            let div = code.checked_div(levels).unwrap_or(0);
            *slot = *code as i32 - (div as i32).wrapping_mul(levels as i32) - offset;
            *code = div;
        }
        (code1 | code2) == 0
    }

    /// `parse_block_codes`.
    fn parse_block_codes(gb: &mut Bits<'_>, audio: &mut [i32; SUBBAND_SAMPLES], abits: i32) -> Result<(), DcaError> {
        let width = BLOCK_CODE_NBITS
            .get((abits - 1) as usize)
            .copied()
            .ok_or(invalid("an invalid block code width"))?;
        let code1 = gb.get(width);
        let code2 = gb.get(width);
        let levels = QUANT_LEVELS.get(abits as usize).copied().unwrap_or(0);
        if Self::decode_blockcodes(code1, code2, levels, audio) {
            Ok(())
        } else {
            Err(invalid("a block code that does not decode"))
        }
    }

    /// `extract_audio`: eight samples of one subband; the flag is true for Huffman codes.
    fn extract_audio(
        &mut self,
        gb: &mut Bits<'_>,
        vlcs: &VlcSet,
        audio: &mut [i32; SUBBAND_SAMPLES],
        abits: i32,
        ch: usize,
    ) -> Result<bool, DcaError> {
        if abits == 0 {
            audio.fill(0);
            return Ok(false);
        }
        if abits as usize <= CODE_BOOKS {
            let book = abits as usize - 1;
            let sel = self.quant_index_sel[ch][book];
            let group = i32::from(QUANT_INDEX_GROUP_SIZE.get(book).copied().unwrap_or(0));
            if sel < group {
                let vlc: &Vlc = vlcs
                    .quant_index
                    .get(book)
                    .and_then(|row| row.get(sel as usize))
                    .ok_or(invalid("a quantization index table"))?;
                for slot in audio.iter_mut() {
                    *slot = vlc
                        .decode(gb)
                        .ok_or(invalid("a quantization index code that matches nothing"))?;
                }
                self.features.insert(Features::HUFFMAN);
                return Ok(true);
            }
            if abits <= 7 {
                Self::parse_block_codes(gb, audio, abits)?;
                self.features.insert(Features::BLOCK_CODES);
                return Ok(false);
            }
        }
        // No further encoding.
        for slot in audio.iter_mut() {
            *slot = gb.get_signed(abits as u32 - 3);
        }
        self.features.insert(Features::RAW_SAMPLES);
        Ok(false)
    }

    /// `inverse_adpcm`.
    fn inverse_adpcm(&mut self, ch: usize, sb_end: usize, ofs: usize, len: usize) {
        let Some(store) = self.store.as_mut() else { return };
        for band in 0..sb_end {
            if self.prediction_mode[ch][band] == 0 {
                continue;
            }
            let pred_id = self.prediction_vq_index[ch][band] as usize;
            for j in 0..len {
                let at = (ofs + j) as isize;
                let history = [
                    store.get(ch, band, at - 4),
                    store.get(ch, band, at - 3),
                    store.get(ch, band, at - 2),
                    store.get(ch, band, at - 1),
                ];
                let x = adpcm_predict(pred_id, history);
                let sample = store.get(ch, band, at);
                store.set(ch, band, at, clip23(sample.wrapping_add(x)));
            }
        }
    }

    // 5.5 - Primary audio data arrays (`parse_subframe_audio`)
    fn parse_subframe_audio(
        &mut self,
        gb: &mut Bits<'_>,
        sf: usize,
        vlcs: &VlcSet,
        sub_pos: &mut usize,
        lfe_pos: &mut usize,
    ) -> Result<(), DcaError> {
        let nsubsubframes = self.nsubsubframes[sf] as usize;
        let nsamples = nsubsubframes * SUBBAND_SAMPLES;
        if *sub_pos + nsamples > self.npcmblocks {
            return Err(invalid("a subband sample buffer overflow"));
        }
        if gb.bits_left() < 0 {
            return Err(invalid("a truncated frame"));
        }
        let nchannels = self.nchannels;

        // VQ encoded subbands.
        for ch in 0..nchannels {
            let mut vq_index = [0usize; BANDS];
            let start = self.subband_vq_start[ch] as usize;
            let end = self.nsubbands[ch] as usize;
            for slot in vq_index.iter_mut().take(end).skip(start) {
                *slot = gb.get(10) as usize;
            }
            if start < end {
                self.features.insert(Features::VQ_HIGH_FREQUENCY);
                let store = self.store.as_mut().ok_or(invalid("no sample buffer"))?;
                // `decode_hf_c`
                for band in start..end {
                    let coefficients = HIGH_FREQ_VQ.get(vq_index.get(band).copied().unwrap_or(0));
                    let scale = self.scale_factors[ch][band][0];
                    for j in 0..nsamples {
                        let coefficient = coefficients.and_then(|row| row.get(j)).copied().unwrap_or(0);
                        let value = i32::from(coefficient).wrapping_mul(scale).wrapping_add(1 << 3) >> 4;
                        store.set(ch, band, (*sub_pos + j) as isize, clip23(value));
                    }
                }
            }
        }

        // Low frequency effect data.
        let mut audio = [0i32; 16];
        if self.lfe_present != 0 {
            let nlfesamples = 2 * self.lfe_present as usize * nsubsubframes;
            for slot in audio.iter_mut().take(nlfesamples) {
                *slot = gb.get_signed(8);
            }
            let index = gb.get(8) as usize;
            let scale = SCALE_FACTOR_QUANT7
                .get(index)
                .copied()
                .ok_or(invalid("an invalid LFE scale factor index"))? as i32;
            // Account for the quantizer step size which is 0.035: `mul23(4697620 /* 0.035 * (1 << 27) */, scale)`.
            let scale = norm(i64::from(4_697_620) * i64::from(scale), 23);
            for (n, &sample) in audio.iter().take(nlfesamples).enumerate() {
                let value = clip23(sample.wrapping_mul(scale) >> 4);
                if let Some(slot) = self.lfe_samples.get_mut(*lfe_pos + n) {
                    *slot = value;
                } else {
                    return Err(invalid("an LFE sample buffer overflow"));
                }
            }
            *lfe_pos += nlfesamples;
        }

        // Audio data.
        let mut ofs = *sub_pos;
        let mut samples = [0i32; SUBBAND_SAMPLES];
        for ssf in 0..nsubsubframes {
            for ch in 0..nchannels {
                if gb.bits_left() < 0 {
                    return Err(invalid("a truncated frame"));
                }
                for band in 0..self.subband_vq_start[ch] as usize {
                    let abits = self.bit_allocation[ch][band];
                    let huffman = self.extract_audio(gb, vlcs, &mut samples, abits, ch)?;
                    let step_size = if self.bit_rate == 3 {
                        LOSSLESS_QUANT.get(abits as usize)
                    } else {
                        LOSSY_QUANT.get(abits as usize)
                    }
                    .copied()
                    .unwrap_or(0) as i32;
                    let trans_ssf = self.transition_mode[sf][ch][band];
                    let mut scale = if trans_ssf == 0 || (ssf as i32) < trans_ssf {
                        self.scale_factors[ch][band][0]
                    } else {
                        self.scale_factors[ch][band][1]
                    };
                    // Adjust the scale factor when the selector indicates a Huffman code.
                    if huffman {
                        let adj = i64::from(self.scale_factor_adj[ch][(abits - 1) as usize]);
                        scale = clip23(((adj * i64::from(scale)) >> 22) as i32);
                    }
                    let out = dequantize(&samples, step_size, scale);
                    let store = self.store.as_mut().ok_or(invalid("no sample buffer"))?;
                    for (k, &value) in out.iter().enumerate() {
                        store.set(ch, band, (ofs + k) as isize, value);
                    }
                }
            }
            // DSYNC
            if (ssf == nsubsubframes - 1 || self.sync_ssf) && gb.get(16) != 0xffff {
                return Err(invalid("a DSYNC check that failed"));
            }
            ofs += SUBBAND_SAMPLES;
        }

        // Inverse ADPCM.
        for ch in 0..nchannels {
            let end = self.nsubbands[ch] as usize;
            self.inverse_adpcm(ch, end, *sub_pos, nsamples);
        }

        // Joint subband coding.
        for ch in 0..nchannels {
            let src_ch = self.joint_intensity_index[ch] - 1;
            if src_ch >= 0 {
                self.features.insert(Features::JOINT_INTENSITY);
                let store = self.store.as_mut().ok_or(invalid("no sample buffer"))?;
                // `decode_joint_c`: the subbands of this channel above its own count, from the source channel.
                for band in self.nsubbands[ch] as usize..self.nsubbands[src_ch as usize] as usize {
                    let scale = self.joint_scale_factors[ch][band];
                    for j in 0..nsamples {
                        let source = store.get(src_ch as usize, band, (*sub_pos + j) as isize);
                        let value = norm(i64::from(source) * i64::from(scale), 17);
                        store.set(ch, band, (*sub_pos + j) as isize, clip23(value));
                    }
                }
            }
        }

        *sub_pos = ofs;
        Ok(())
    }

    /// `parse_frame_data` with HEADER_CORE.
    fn parse_frame_data(&mut self, gb: &mut Bits<'_>) -> Result<(), DcaError> {
        let vlcs = VlcSet::get().ok_or(invalid("the Huffman tables"))?;
        self.parse_coding_header(gb)?;
        let mut sub_pos = 0;
        let mut lfe_pos = LFE_HISTORY;
        for sf in 0..self.nsubframes {
            self.parse_subframe_header(gb, sf, vlcs)?;
            self.parse_subframe_audio(gb, sf, vlcs, &mut sub_pos, &mut lfe_pos)?;
        }
        let store = self.store.as_mut().ok_or(invalid("no sample buffer"))?;
        for ch in 0..self.nchannels {
            // Determine the number of active subbands for this channel.
            let mut nsubbands = self.nsubbands[ch];
            if self.joint_intensity_index[ch] != 0 {
                nsubbands = nsubbands.max(self.nsubbands[(self.joint_intensity_index[ch] - 1) as usize]);
            }
            // Update the history for ADPCM, then clear the inactive subbands.
            for band in 0..BANDS {
                if (band as i32) < nsubbands {
                    store.roll_history(ch, band);
                } else {
                    store.clear_band(ch, band);
                }
            }
        }
        Ok(())
    }

    /// `ff_dca_set_channel_layout` for the default channel order: the speakers in the order of the output planes and
    /// the `AV_CH_*` mask.
    fn channel_order(mask: u32) -> (Vec<usize>, u64) {
        let mut wav_map = [usize::MAX; 18];
        let mut wav_mask: u64 = 0;
        for dca_ch in 0..28usize {
            if mask & (1 << dca_ch) != 0 {
                let wav_ch = usize::from(DCA2WAV.get(dca_ch).copied().unwrap_or(0));
                if wav_mask & (1 << wav_ch) == 0 {
                    if let Some(slot) = wav_map.get_mut(wav_ch) {
                        *slot = dca_ch;
                    }
                    wav_mask |= 1 << wav_ch;
                }
            }
        }
        let order = wav_map
            .iter()
            .copied()
            .filter(|&speaker| speaker != usize::MAX)
            .collect();
        (order, wav_mask)
    }

    /// `filter_frame_float` for a core without extensions.
    fn filter_float(&mut self) -> Result<Frame, DcaError> {
        let nsamples = self.npcmblocks * PCMBLOCK_SAMPLES;
        let (order, layout) = Self::channel_order(self.ch_mask);
        let mut speakers: Vec<Vec<f32>> = vec![Vec::new(); SPEAKER_COUNT];
        for speaker in 0..SPEAKER_COUNT {
            if self.ch_mask & (1 << speaker) != 0 {
                if let Some(plane) = speakers.get_mut(speaker) {
                    *plane = vec![0.0; nsamples];
                }
            }
        }
        let coefficients: &[f32] = if self.filter_perfect {
            &FIR_32BANDS_PERFECT
        } else {
            &FIR_32BANDS_NONPERFECT
        };
        if !self.filter_perfect {
            self.features.insert(Features::NONPERFECT_FILTER);
        }
        let store = self.store.as_ref().ok_or(invalid("no sample buffer"))?;

        // Filter the primary channels.
        for ch in 0..self.nchannels {
            let speaker = PRM_CH_TO_SPKR
                .get(self.audio_mode)
                .and_then(|row| row.get(ch))
                .copied()
                .filter(|&s| s >= 0)
                .ok_or(invalid("a channel without a speaker"))? as usize;
            let plane = speakers.get_mut(speaker).ok_or(invalid("a speaker out of range"))?;
            let history = self.history.get_mut(ch).ok_or(invalid("a channel out of range"))?;
            dsp::sub_qmf32_float(
                &mut self.imdct,
                history,
                plane,
                store,
                ch,
                coefficients,
                self.npcmblocks,
            )?;
        }

        // Filter the LFE channel.
        if self.lfe_present != 0 {
            let dec_select = usize::from(self.lfe_present == 1);
            self.features.insert(if dec_select == 1 {
                Features::LFE_128
            } else {
                Features::LFE_64
            });
            let table: &[f32] = if dec_select == 1 { &LFE_FIR_128 } else { &LFE_FIR_64 };
            let plane = speakers
                .get_mut(SPEAKER_LFE1)
                .ok_or(invalid("a speaker out of range"))?;
            dsp::lfe_fir_float(
                plane,
                &self.lfe_samples,
                LFE_HISTORY,
                table,
                self.npcmblocks,
                dec_select,
            )?;
            // Update the LFE history.
            let nlfesamples = self.npcmblocks >> (dec_select + 1);
            for n in (0..LFE_HISTORY).rev() {
                let value = self.lfe_samples.get(nlfesamples + n).copied().unwrap_or(0);
                if let Some(slot) = self.lfe_samples.get_mut(n) {
                    *slot = value;
                }
            }
        }

        // Front sum/difference decoding.
        if (self.sumdiff_front && self.audio_mode > 0) || self.audio_mode == AMODE_STEREO_SUMDIFF {
            self.features.insert(Features::SUM_DIFFERENCE);
            butterflies(&mut speakers, SPEAKER_L as usize, SPEAKER_R as usize);
        }
        // Surround sum/difference decoding.
        if self.sumdiff_surround && self.audio_mode >= AMODE_2F2R {
            self.features.insert(Features::SUM_DIFFERENCE);
            butterflies(&mut speakers, SPEAKER_LS as usize, SPEAKER_RS as usize);
        }

        let mut planes = Vec::with_capacity(order.len());
        for speaker in order {
            planes.push(
                speakers
                    .get(speaker)
                    .cloned()
                    .ok_or(invalid("a speaker out of range"))?,
            );
        }
        Ok(Frame {
            planes,
            channel_layout: layout,
            samples_per_channel: nsamples,
            sample_rate: self.sample_rate,
            bit_rate: if self.bit_rate > 3 { self.bit_rate } else { 0 },
            matrix_encoding_dolby: self.audio_mode == AMODE_STEREO_TOTAL,
            features: self.features,
        })
    }
}

/// `butterflies_float_c` on two speakers' planes.
fn butterflies(speakers: &mut [Vec<f32>], first: usize, second: usize) {
    let Some(mut v2) = speakers.get_mut(second).map(std::mem::take) else {
        return;
    };
    if let Some(v1) = speakers.get_mut(first) {
        for (a, b) in v1.iter_mut().zip(v2.iter_mut()) {
            let t = *a - *b;
            *a += *b;
            *b = t;
        }
    }
    if let Some(slot) = speakers.get_mut(second) {
        *slot = v2;
    }
}
