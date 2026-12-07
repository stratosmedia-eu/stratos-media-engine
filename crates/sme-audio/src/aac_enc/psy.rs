// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2008 Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported to Rust, 2026-11-06.
// Derived from: ffmpeg/libavcodec/aacpsy.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/psymodel.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/psymodel.h @ 1041abdc962f
//! The AAC encoder's psychoacoustic model: the 3GPP TS 26.403-inspired threshold and bit-demand model with LAME's
//! block switching (`ff_aac_psy_model` = `psy_3gpp_init`, `psy_lame_window`, `psy_3gpp_analyze`). Float arithmetic
//! follows the C expressions (including where C computes in double), so the results are those of FFmpeg's C code.
//!
//! Two quirks of the C code are kept on purpose because they shape the output: the band width of the spreading
//! factors is measured from the first band (`coeffs->barks`), and the spread energy of a short window other than the
//! first starts from zero (`spread_en[0]`).

use super::arr::Arr;
use super::{EIGHT_SHORT_SEQUENCE, LONG_START_SEQUENCE, LONG_STOP_SEQUENCE, ONLY_LONG_SEQUENCE, c_f2i, ffmax, ffmin};

const PSY_3GPP_THR_SPREAD_HI: f32 = 1.5;
const PSY_3GPP_THR_SPREAD_LOW: f32 = 3.0;
const PSY_3GPP_EN_SPREAD_HI_L1: f32 = 2.0;
const PSY_3GPP_EN_SPREAD_HI_S: f32 = 1.5;
const PSY_3GPP_EN_SPREAD_LOW_L: f32 = 3.0;
const PSY_3GPP_EN_SPREAD_LOW_S: f32 = 2.0;
const PSY_3GPP_RPEMIN: f32 = 0.01;
const PSY_3GPP_RPELEV: f32 = 2.0;
const PSY_3GPP_C1: f32 = 3.0;
const PSY_3GPP_C2: f32 = 1.321_928_1;
const PSY_3GPP_C3: f32 = 0.559_357_3;
const PSY_SNR_1DB: f32 = 7.943_282e-1;
const PSY_SNR_25DB: f32 = 3.162_277_6e-3;
const PSY_3GPP_SAVE_SLOPE_L: f32 = -0.466_666_67;
const PSY_3GPP_SAVE_SLOPE_S: f32 = -0.363_636_37;
const PSY_3GPP_SAVE_ADD_L: f32 = -0.842_857_1;
const PSY_3GPP_SAVE_ADD_S: f32 = -0.75;
const PSY_3GPP_SPEND_SLOPE_L: f32 = 0.666_666_7;
const PSY_3GPP_SPEND_SLOPE_S: f32 = 0.818_181_8;
const PSY_3GPP_SPEND_ADD_L: f32 = -0.35;
const PSY_3GPP_SPEND_ADD_S: f32 = -0.261_111_1;
const PSY_3GPP_CLIP_LO_L: f32 = 0.2;
const PSY_3GPP_CLIP_LO_S: f32 = 0.2;
const PSY_3GPP_CLIP_HI_L: f32 = 0.95;
const PSY_3GPP_CLIP_HI_S: f32 = 0.75;
const PSY_3GPP_AH_THR_LONG: f32 = 0.5;
const PSY_3GPP_AH_THR_SHORT: f32 = 0.63;
const PSY_PE_FORGET_SLOPE: f32 = 511.0;
const AH_NONE: i32 = 0;
const AH_INACTIVE: i32 = 1;
const AH_ACTIVE: i32 = 2;
const PSY_LAME_FIR_LEN: usize = 21;
const AAC_BLOCK_SIZE_LONG: usize = 1024;
const AAC_BLOCK_SIZE_SHORT: usize = 128;
const AAC_NUM_BLOCKS_SHORT: usize = 8;
const PSY_LAME_NUM_SUBBLOCKS: usize = 2;
const ATH_ADD: f32 = 4.0;

fn bits_to_pe(bits: f32) -> f32 {
    bits * 1.18
}

fn pe_to_bits(pe: f32) -> f32 {
    pe / 1.18
}

/// `psy_abr_map` (kbps per channel, `st_lrm`).
const PSY_ABR_MAP: [(i32, f32); 13] = [
    (8, 7.60),
    (16, 7.60),
    (24, 7.60),
    (32, 7.60),
    (40, 7.60),
    (48, 7.60),
    (56, 7.60),
    (64, 7.40),
    (80, 7.00),
    (96, 6.60),
    (112, 6.20),
    (128, 6.20),
    (160, 6.20),
];

/// `psy_fir_coeffs` (each a double expression converted to float).
const PSY_FIR_COEFFS: [f32; 10] = [
    (-8.65163e-18_f64 * 2.0) as f32,
    (-0.00851586_f64 * 2.0) as f32,
    (-6.74764e-18_f64 * 2.0) as f32,
    (0.0209036_f64 * 2.0) as f32,
    (-3.36639e-17_f64 * 2.0) as f32,
    (-0.0438162_f64 * 2.0) as f32,
    (-1.54175e-17_f64 * 2.0) as f32,
    (0.0931738_f64 * 2.0) as f32,
    (-5.52212e-17_f64 * 2.0) as f32,
    (-0.313819_f64 * 2.0) as f32,
];

/// `window_grouping`.
const WINDOW_GROUPING: [u8; 9] = [0xB6, 0x6C, 0xD8, 0xB2, 0x66, 0xC6, 0x96, 0x36, 0x36];

/// What the model gives the coder for one band (`FFPsyBand`).
#[derive(Debug, Clone, Copy, Default)]
pub struct PsyBand {
    /// `bits`.
    pub bits: i32,
    /// `energy`.
    pub energy: f32,
    /// `threshold`.
    pub threshold: f32,
    /// `spread`.
    pub spread: f32,
}

/// One channel's band information (`FFPsyChannel`).
#[derive(Debug, Clone)]
pub struct PsyChannel {
    /// `psy_bands`.
    pub psy_bands: Arr<PsyBand, 128>,
    /// `entropy`.
    pub entropy: f32,
}

/// Window decision for one channel (`FFPsyWindowInfo`).
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowInfo {
    /// Current, previous and next window sequence.
    pub window_type: Arr<i32, 3>,
    /// 1 for the KBD window, 0 for the sine window.
    pub window_shape: i32,
    /// 1 or 8.
    pub num_windows: usize,
    /// Group lengths.
    pub grouping: Arr<i32, 8>,
    /// Peak of each window's input.
    pub clipping: Arr<f32, 8>,
}

#[derive(Debug, Clone, Copy, Default)]
struct AacPsyBand {
    energy: f32,
    thr: f32,
    thr_quiet: f32,
    nz_lines: f32,
    active_lines: f32,
    pe: f32,
    pe_const: f32,
    norm_fac: f32,
    avoid_holes: i32,
}

#[derive(Debug, Clone)]
struct AacPsyChannel {
    band: Arr<AacPsyBand, 128>,
    prev_band: Arr<AacPsyBand, 128>,
    next_grouping: u8,
    next_window_seq: i32,
    attack_threshold: f32,
    prev_energy_subshort: Arr<f32, { AAC_NUM_BLOCKS_SHORT * PSY_LAME_NUM_SUBBLOCKS }>,
    prev_attack: i32,
    next_attack0_zero: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct AacPsyCoeffs {
    ath: f32,
    barks: f32,
    spread_low: Arr<f32, 2>,
    spread_hi: Arr<f32, 2>,
    min_snr: f32,
}

/// The model's state (`FFPsyContext` with its `AacPsyContext`).
pub struct Psy {
    /// `ctx->ch`: the band information per channel.
    pub ch: Vec<PsyChannel>,
    /// Channels per group (`group[i].num_ch`).
    group_num_ch: Vec<usize>,
    bands: Arr<&'static [u8], 2>,
    num_bands: Arr<usize, 2>,
    /// `ctx->cutoff`: the low-pass the coder sets (0 before the first frame).
    pub cutoff: i32,
    /// `bitres.size`.
    pub bitres_size: i32,
    /// `bitres.bits`.
    pub bitres_bits: i32,
    /// `bitres.alloc`.
    pub bitres_alloc: i32,
    chan_bitrate: i32,
    frame_bits: i32,
    fill_level: i32,
    pe_min: f32,
    pe_max: f32,
    pe_previous: f32,
    psy_coef: Arr<Arr<AacPsyCoeffs, 64>, 2>,
    pch: Vec<AacPsyChannel>,
    bit_rate: i64,
    channels: i64,
    sample_rate: i64,
}

/// `AAC_CUTOFF_FROM_BITRATE`.
pub fn aac_cutoff_from_bitrate(bit_rate: i64, channels: i64, sample_rate: i64) -> i64 {
    if bit_rate == 0 || channels == 0 {
        return sample_rate / 2;
    }
    let per = bit_rate / channels;
    let a = (per / 5).max(per * 15 / 32 - 5500);
    let inner = a.min(3000 + per / 4).min(12000 + per / 16);
    inner.min(22000).min(sample_rate / 2)
}

fn calc_bark(f: f32) -> f32 {
    13.3_f32 * (0.00076_f32 * f).atan() + 3.5_f32 * ((f / 7500.0) * (f / 7500.0)).atan()
}

fn ath(f: f32, add: f32) -> f32 {
    let f = f64::from(f / 1000.0);
    let add = f64::from(add);
    (3.64 * f.powf(-0.8) - 6.8 * (-0.6 * (f - 3.4) * (f - 3.4)).exp()
        + 6.0 * (-0.15 * (f - 8.7) * (f - 8.7)).exp()
        + (0.6 + 0.04 * add) * 0.001 * f * f * f * f) as f32
}

/// `ff_exp10` of a float argument, returned as float.
fn exp10(x: f32) -> f32 {
    (std::f64::consts::LOG2_10 * f64::from(x)).exp2() as f32
}

fn av_clipf(a: f32, amin: f32, amax: f32) -> f32 {
    ffmin(ffmax(a, amin), amax)
}

/// `psy_abr_map[i]`.
fn abr(i: usize) -> (i32, f32) {
    PSY_ABR_MAP.get(i).copied().unwrap_or((0, 0.0))
}

/// `psy_fir_coeffs[j]`.
fn fir(j: usize) -> f32 {
    PSY_FIR_COEFFS.get(j).copied().unwrap_or(0.0)
}

fn lame_calc_attack_threshold(bitrate: i32) -> f32 {
    let mut lower_range = 12;
    let mut upper_range = 12;
    let mut lower_range_kbps = abr(12).0;
    let mut upper_range_kbps = abr(12).0;
    for i in 1..13 {
        if bitrate.max(abr(i).0) != bitrate {
            upper_range = i;
            upper_range_kbps = abr(i).0;
            lower_range = i - 1;
            lower_range_kbps = abr(i - 1).0;
            break;
        }
    }
    if (upper_range_kbps - bitrate) > (bitrate - lower_range_kbps) {
        return abr(lower_range).1;
    }
    abr(upper_range).1
}

impl Psy {
    /// `ff_psy_init` with `psy_3gpp_init`: `bands`/`num_bands` for long and short windows, `groups` true for a channel
    /// pair element.
    pub fn new(
        bit_rate: i64,
        channels: usize,
        sample_rate: u32,
        bands: [&'static [u8]; 2],
        num_bands: [usize; 2],
        groups: &[bool],
    ) -> Option<Self> {
        let ch_count = i64::try_from(channels).ok()?;
        let sr = i64::from(sample_rate);
        let srf = sample_rate as f32;
        let chan_bitrate = c_f2i(bit_rate as f32 / channels as f32);
        let bandwidth = aac_cutoff_from_bitrate(bit_rate, ch_count, sr) as i32;
        if bandwidth <= 0 {
            return None;
        }
        let num_bark = calc_bark(bandwidth as f32);
        let frame_bits =
            2560.min(chan_bitrate.checked_mul(AAC_BLOCK_SIZE_LONG as i32)? / i32::try_from(sample_rate).ok()?);
        let pe_min = 8.0_f32 * AAC_BLOCK_SIZE_LONG as f32 * bandwidth as f32 / (srf * 2.0);
        let pe_max = 12.0_f32 * AAC_BLOCK_SIZE_LONG as f32 * bandwidth as f32 / (srf * 2.0);
        let mut bitres_size = 6144 - frame_bits;
        bitres_size -= bitres_size % 8;
        let minath = ath((3410.0 - 0.733 * f64::from(ATH_ADD)) as f32, ATH_ADD);
        let mut psy_coef: Arr<Arr<AacPsyCoeffs, 64>, 2> = Arr::default();
        for (j, coeffs) in psy_coef.iter_mut().enumerate() {
            let band_sizes = bands.get(j).copied().unwrap_or(&[]);
            let nb = num_bands.get(j).copied().unwrap_or(0).min(band_sizes.len()).min(64);
            let bsz = |g: usize| band_sizes.get(g).copied().unwrap_or(0);
            let line_to_frequency = srf / if j == 1 { 256.0_f32 } else { 2048.0 };
            let avg_chan_bits = chan_bitrate as f32 * if j == 1 { 128.0_f32 } else { 1024.0 } / srf;
            let bark_pe = 0.024_f32 * bits_to_pe(avg_chan_bits) / num_bark;
            let en_spread_low = if j == 1 {
                PSY_3GPP_EN_SPREAD_LOW_S
            } else {
                PSY_3GPP_EN_SPREAD_LOW_L
            };
            let en_spread_hi = if j == 1 || chan_bitrate as f32 <= 22.0 {
                PSY_3GPP_EN_SPREAD_HI_S
            } else {
                PSY_3GPP_EN_SPREAD_HI_L1
            };
            let mut i = 0_i32;
            let mut prev = 0.0_f32;
            for g in 0..nb {
                i += i32::from(bsz(g));
                let bark = calc_bark((i - 1) as f32 * line_to_frequency);
                coeffs[g].barks = ((f64::from(bark + prev)) / 2.0) as f32;
                prev = bark;
            }
            let first_barks = coeffs[0].barks;
            for g in 0..nb.saturating_sub(1) {
                // FFmpeg measures from the first band here (`coeffs->barks`), kept for identical output.
                let bark_width = coeffs[g + 1].barks - first_barks;
                let coeff = &mut coeffs[g];
                coeff.spread_low[0] = exp10(-bark_width * PSY_3GPP_THR_SPREAD_LOW);
                coeff.spread_hi[0] = exp10(-bark_width * PSY_3GPP_THR_SPREAD_HI);
                coeff.spread_low[1] = exp10(-bark_width * en_spread_low);
                coeff.spread_hi[1] = exp10(-bark_width * en_spread_hi);
                let pe_min = bark_pe * bark_width;
                let minsnr = (f64::from(pe_min / f32::from(bsz(g))).exp2() - 1.5) as f32;
                coeff.min_snr = av_clipf(1.0 / minsnr, PSY_SNR_25DB, PSY_SNR_1DB);
            }
            let mut start = 0_i32;
            for g in 0..nb {
                let mut minscale = ath(start as f32 * line_to_frequency, ATH_ADD);
                for i in 1..i32::from(bsz(g)) {
                    minscale = ffmin(minscale, ath((start + i) as f32 * line_to_frequency, ATH_ADD));
                }
                coeffs[g].ath = minscale - minath;
                start += i32::from(bsz(g));
            }
        }
        let attack_threshold = lame_calc_attack_threshold((bit_rate / ch_count / 1000) as i32);
        let pch = vec![
            AacPsyChannel {
                band: Arr::default(),
                prev_band: Arr::default(),
                next_grouping: 0,
                next_window_seq: ONLY_LONG_SEQUENCE,
                attack_threshold,
                prev_energy_subshort: Arr::new(10.0),
                prev_attack: 0,
                next_attack0_zero: false,
            };
            channels
        ];
        Some(Self {
            ch: vec![
                PsyChannel {
                    psy_bands: Arr::default(),
                    entropy: 0.0
                };
                channels * 2
            ],
            group_num_ch: groups.iter().map(|&pair| if pair { 2 } else { 1 }).collect(),
            bands: Arr::from(bands),
            num_bands: Arr::from(num_bands),
            cutoff: 0,
            bitres_size,
            bitres_bits: 0,
            bitres_alloc: 0,
            chan_bitrate,
            frame_bits,
            fill_level: bitres_size,
            pe_min,
            pe_max,
            pe_previous: 0.0,
            psy_coef,
            pch,
            bit_rate,
            channels: ch_count,
            sample_rate: sr,
        })
    }

    /// Band sizes for long (`false`) or short (`true`) windows.
    pub fn bands(&self, short: bool) -> &'static [u8] {
        self.bands[usize::from(short)]
    }

    /// Number of bands for long or short windows.
    pub fn num_bands(&self, short: bool) -> usize {
        self.num_bands[usize::from(short)]
    }

    /// `psy_lame_window`: the window decision for `channel` from this frame's samples (`audio`, 1024 behind the
    /// lookahead) and the lookahead `la` (`None` while flushing). `buf` is the channel's whole 3072-sample buffer and
    /// `la` the offset of the lookahead in it.
    pub fn window(&mut self, buf: &[f32], la: Option<usize>, channel: usize, prev_type: i32) -> WindowInfo {
        let mut wi = WindowInfo::default();
        let Some(pch) = self.pch.get_mut(channel) else {
            return wi;
        };
        let mut grouping = 0;
        let mut uselongblock = true;
        let mut attacks: Arr<i32, { AAC_NUM_BLOCKS_SHORT + 1 }> = Arr::new(0);
        if let Some(la) = la {
            let mut hpfsmpl: Arr<f32, AAC_BLOCK_SIZE_LONG> = Arr::new(0.0);
            let mut attack_intensity: Arr<f32, { (AAC_NUM_BLOCKS_SHORT + 1) * PSY_LAME_NUM_SUBBLOCKS }> = Arr::new(0.0);
            let mut energy_subshort: Arr<f32, { (AAC_NUM_BLOCKS_SHORT + 1) * PSY_LAME_NUM_SUBBLOCKS }> = Arr::new(0.0);
            let mut energy_short: Arr<f32, { AAC_NUM_BLOCKS_SHORT + 1 }> = Arr::new(0.0);
            let firbuf = (la + AAC_BLOCK_SIZE_SHORT / 4).saturating_sub(PSY_LAME_FIR_LEN);
            let fb = |i: usize| buf.get(firbuf + i).copied().unwrap_or(0.0);
            // psy_hp_filter
            for (i, h) in hpfsmpl.iter_mut().enumerate() {
                let mut sum1 = fb(i + (PSY_LAME_FIR_LEN - 1) / 2);
                let mut sum2 = 0.0_f32;
                let mut j = 0;
                while j < ((PSY_LAME_FIR_LEN - 1) / 2) - 1 {
                    sum1 += fir(j) * (fb(i + j) + fb(i + PSY_LAME_FIR_LEN - j));
                    sum2 += fir(j + 1) * (fb(i + j + 1) + fb(i + PSY_LAME_FIR_LEN - j - 1));
                    j += 2;
                }
                *h = (sum1 + sum2) * 32768.0;
            }
            for i in 0..PSY_LAME_NUM_SUBBLOCKS {
                let base = (AAC_NUM_BLOCKS_SHORT - 1) * PSY_LAME_NUM_SUBBLOCKS;
                energy_subshort[i] = pch.prev_energy_subshort[i + base];
                attack_intensity[i] = energy_subshort[i] / pch.prev_energy_subshort[i + base - 2];
                energy_short[0] += energy_subshort[i];
            }
            let step = AAC_BLOCK_SIZE_LONG / (AAC_NUM_BLOCKS_SHORT * PSY_LAME_NUM_SUBBLOCKS);
            for i in 0..AAC_NUM_BLOCKS_SHORT * PSY_LAME_NUM_SUBBLOCKS {
                let mut p = 1.0_f32;
                for &v in &hpfsmpl[i * step..(i + 1) * step] {
                    p = ffmax(p, v.abs());
                }
                pch.prev_energy_subshort[i] = p;
                energy_subshort[i + PSY_LAME_NUM_SUBBLOCKS] = p;
                energy_short[1 + i / PSY_LAME_NUM_SUBBLOCKS] += p;
                let before = energy_subshort[i + PSY_LAME_NUM_SUBBLOCKS - 2];
                if p > before {
                    p /= before;
                } else if before > p * 10.0 {
                    p = before / (p * 10.0);
                } else {
                    p = 0.0;
                }
                attack_intensity[i + PSY_LAME_NUM_SUBBLOCKS] = p;
            }
            for (i, &ai) in attack_intensity.iter().enumerate() {
                let a = &mut attacks[i / PSY_LAME_NUM_SUBBLOCKS];
                if *a == 0 && ai > pch.attack_threshold {
                    *a = (i % PSY_LAME_NUM_SUBBLOCKS) as i32 + 1;
                }
            }
            let mut att_sum = 0;
            for i in 1..AAC_NUM_BLOCKS_SHORT + 1 {
                let u = energy_short[i - 1];
                let v = energy_short[i];
                let m = ffmax(u, v);
                if m < 40000.0 && u < 2.3 * v && v < 2.3 * u {
                    if i == 1 && attacks[0] < attacks[i] {
                        attacks[0] = 0;
                    }
                    attacks[i] = 0;
                }
                att_sum += attacks[i];
            }
            if pch.next_attack0_zero {
                attacks[0] = 0;
            }
            pch.next_attack0_zero = attacks[AAC_NUM_BLOCKS_SHORT] == 0;
            if attacks[0] <= pch.prev_attack {
                attacks[0] = 0;
            }
            att_sum += attacks[0];
            if pch.prev_attack == PSY_LAME_NUM_SUBBLOCKS as i32 || att_sum != 0 {
                uselongblock = false;
                for i in 1..AAC_NUM_BLOCKS_SHORT + 1 {
                    if attacks[i] != 0 && attacks[i - 1] != 0 {
                        attacks[i] = 0;
                    }
                }
            }
        } else {
            uselongblock = prev_type != EIGHT_SHORT_SEQUENCE;
        }
        // lame_apply_block_type
        let mut blocktype = ONLY_LONG_SEQUENCE;
        if uselongblock {
            if pch.next_window_seq == EIGHT_SHORT_SEQUENCE {
                blocktype = LONG_STOP_SEQUENCE;
            }
        } else {
            blocktype = EIGHT_SHORT_SEQUENCE;
            if pch.next_window_seq == ONLY_LONG_SEQUENCE {
                pch.next_window_seq = LONG_START_SEQUENCE;
            }
            if pch.next_window_seq == LONG_STOP_SEQUENCE {
                pch.next_window_seq = EIGHT_SHORT_SEQUENCE;
            }
        }
        wi.window_type[0] = pch.next_window_seq;
        pch.next_window_seq = blocktype;
        wi.window_type[1] = prev_type;
        if wi.window_type[0] != EIGHT_SHORT_SEQUENCE {
            wi.num_windows = 1;
            wi.grouping[0] = 1;
            wi.window_shape = i32::from(wi.window_type[0] != LONG_START_SEQUENCE);
        } else {
            let mut lastgrp = 0;
            wi.num_windows = 8;
            wi.window_shape = 0;
            for i in 0..8 {
                if (pch.next_grouping >> i) & 1 == 0 {
                    lastgrp = i;
                }
                wi.grouping[lastgrp] += 1;
            }
        }
        for (i, &a) in attacks.iter().enumerate() {
            if a != 0 {
                grouping = i;
                break;
            }
        }
        pch.next_grouping = WINDOW_GROUPING.get(grouping).copied().unwrap_or(0);
        pch.prev_attack = attacks[AAC_NUM_BLOCKS_SHORT - 1];
        wi
    }

    /// `ff_psy_find_group(..)->num_ch`.
    fn group_channels(&self, channel: usize) -> usize {
        let mut ch = 0;
        for &n in &self.group_num_ch {
            ch += n;
            if ch > channel {
                return n;
            }
        }
        1
    }

    /// `psy_3gpp_analyze`: thresholds for the channels of the element starting at `channel`.
    pub fn analyze(&mut self, channel: usize, coeffs: &[&[f32]], wi: &[WindowInfo]) {
        let n = self.group_channels(channel);
        for ch in 0..n {
            if let (Some(c), Some(w)) = (coeffs.get(ch), wi.get(ch)) {
                self.analyze_channel(channel + ch, c, w);
            }
        }
    }

    fn analyze_channel(&mut self, channel: usize, coefs: &[f32], wi: &WindowInfo) {
        let short = wi.num_windows == 8;
        let num_bands = if short {
            self.num_bands[1].min(16)
        } else {
            self.num_bands[0].min(64)
        };
        let band_sizes = self.bands[usize::from(short)];
        let avoid_hole_thr = if short {
            PSY_3GPP_AH_THR_SHORT
        } else {
            PSY_3GPP_AH_THR_LONG
        };
        let bandwidth = if self.cutoff != 0 {
            i64::from(self.cutoff)
        } else {
            aac_cutoff_from_bitrate(self.bit_rate, self.channels, self.sample_rate)
        };
        let cutoff = (bandwidth * 2048 / wi.num_windows as i64 / self.sample_rate) as i32;
        let chan_bitrate = self.chan_bitrate;
        let Some(pch) = self.pch.get_mut(channel) else { return };
        let coeffs = &mut self.psy_coef[usize::from(short)];
        let mut spread_en: Arr<f32, 128> = Arr::new(0.0);
        let mut a = 0.0_f32;
        let mut active_lines = 0.0_f32;
        let mut norm_fac = 0.0_f32;
        let mut pe = if chan_bitrate > 32000 {
            0.0
        } else {
            ffmax(50.0, 100.0 - chan_bitrate as f32 * 100.0 / 32000.0)
        };
        let bs = |g: usize| band_sizes.get(g).copied().map_or(0, usize::from);
        let nwin16 = wi.num_windows * 16;

        // calc_thr_3gpp
        let mut start = 0;
        let mut w = 0;
        while w < nwin16 {
            let mut wstart = 0;
            for g in 0..num_bands {
                let band = &mut pch.band[(w + g) & 127];
                let mut form_factor = 0.0_f32;
                band.energy = 0.0;
                if wstart < cutoff {
                    for i in 0..bs(g) {
                        let c = coefs.get(start + i).copied().unwrap_or(0.0);
                        band.energy += c * c;
                        form_factor += c.abs().sqrt();
                    }
                }
                let temp = if band.energy > 0.0 {
                    (bs(g) as f32 / band.energy).sqrt()
                } else {
                    0.0
                };
                band.thr = band.energy * 0.001_258_925;
                band.nz_lines = form_factor * temp.sqrt();
                start += bs(g);
                wstart += bs(g) as i32;
            }
            w += 16;
        }

        let mut w = 0;
        while w < nwin16 {
            let bands = &mut pch.band;
            // FFmpeg seeds index 0, not w (`spread_en[0]`), kept for identical output.
            spread_en[0] = bands[w].energy;
            for g in 1..num_bands {
                bands[w + g].thr = ffmax(bands[w + g].thr, bands[w + g - 1].thr * coeffs[g].spread_hi[0]);
                spread_en[w + g] = ffmax(bands[w + g].energy, spread_en[w + g - 1] * coeffs[g].spread_hi[1]);
            }
            for g in (0..num_bands.saturating_sub(1)).rev() {
                bands[w + g].thr = ffmax(bands[w + g].thr, bands[w + g + 1].thr * coeffs[g].spread_low[0]);
                spread_en[w + g] = ffmax(spread_en[w + g], spread_en[w + g + 1] * coeffs[g].spread_low[1]);
            }
            for g in 0..num_bands {
                let band = &mut bands[w + g];
                band.thr = ffmax(band.thr, coeffs[g].ath);
                band.thr_quiet = band.thr;
                if !(wi.window_type[0] == LONG_STOP_SEQUENCE || (w == 0 && wi.window_type[1] == LONG_START_SEQUENCE)) {
                    band.thr = ffmax(
                        PSY_3GPP_RPEMIN * band.thr,
                        ffmin(band.thr, PSY_3GPP_RPELEV * pch.prev_band[w + g].thr_quiet),
                    );
                }
                pe += calc_pe_3gpp(band);
                a += band.pe_const;
                active_lines += band.active_lines;
                if spread_en[w + g] * avoid_hole_thr > band.energy || coeffs[g].min_snr > 1.0 {
                    band.avoid_holes = AH_NONE;
                } else {
                    band.avoid_holes = AH_INACTIVE;
                }
            }
            w += 16;
        }

        if let Some(c) = self.ch.get_mut(channel) {
            c.entropy = pe;
        }
        // calc_bit_demand
        let desired_bits = {
            let (bitsave_slope, bitsave_add, bitspend_slope, bitspend_add, clip_low, clip_high) = if short {
                (
                    PSY_3GPP_SAVE_SLOPE_S,
                    PSY_3GPP_SAVE_ADD_S,
                    PSY_3GPP_SPEND_SLOPE_S,
                    PSY_3GPP_SPEND_ADD_S,
                    PSY_3GPP_CLIP_LO_S,
                    PSY_3GPP_CLIP_HI_S,
                )
            } else {
                (
                    PSY_3GPP_SAVE_SLOPE_L,
                    PSY_3GPP_SAVE_ADD_L,
                    PSY_3GPP_SPEND_SLOPE_L,
                    PSY_3GPP_SPEND_ADD_L,
                    PSY_3GPP_CLIP_LO_L,
                    PSY_3GPP_CLIP_HI_L,
                )
            };
            let bits = self.bitres_bits;
            let size = self.bitres_size;
            self.fill_level += self.frame_bits - bits;
            self.fill_level = self.fill_level.clamp(0, size.max(0));
            let fill_level = av_clipf(self.fill_level as f32 / size as f32, clip_low, clip_high);
            let clipped_pe = av_clipf(pe, self.pe_min, self.pe_max);
            let bit_save = (fill_level + bitsave_add) * bitsave_slope;
            let bit_spend = (fill_level + bitspend_add) * bitspend_slope;
            let bit_factor =
                1.0 - bit_save + ((bit_spend - bit_save) / (self.pe_max - self.pe_min)) * (clipped_pe - self.pe_min);
            self.pe_max = ffmax(pe, self.pe_max);
            let forgetful_min_pe = ((self.pe_min * PSY_PE_FORGET_SLOPE) + ffmax(self.pe_min, pe * (pe / self.pe_max)))
                / (PSY_PE_FORGET_SLOPE + 1.0);
            self.pe_min = ffmin(pe, forgetful_min_pe);
            let a1 = self.frame_bits as f32 * bit_factor;
            let b1 = (self.frame_bits + size - bits).max(self.frame_bits / 8);
            c_f2i(ffmin(a1, b1 as f32)) as f32
        };
        let mut desired_pe = bits_to_pe(desired_bits);
        if self.bitres_bits > 0 {
            desired_pe *= av_clipf(self.pe_previous / bits_to_pe(self.bitres_bits as f32), 0.85, 1.15);
        }
        self.pe_previous = bits_to_pe(desired_bits);
        self.bitres_alloc = c_f2i(desired_bits);

        let Some(pch) = self.pch.get_mut(channel) else { return };
        let coeffs = &mut self.psy_coef[usize::from(short)];
        if desired_pe < pe {
            let mut reduction;
            let mut w = 0;
            while w < nwin16 {
                reduction = calc_reduction_3gpp(a, desired_pe, pe, active_lines);
                pe = 0.0;
                a = 0.0;
                active_lines = 0.0;
                for g in 0..num_bands {
                    let band = &mut pch.band[w + g];
                    band.thr = calc_reduced_thr_3gpp(band, coeffs[g].min_snr, reduction);
                    pe += calc_pe_3gpp(band);
                    a += band.pe_const;
                    active_lines += band.active_lines;
                }
                w += 16;
            }
            let mut delta_pe = 0.0_f32;
            reduction = f32::NAN;
            for _ in 0..2 {
                let mut pe_no_ah = 0.0_f32;
                active_lines = 0.0;
                a = 0.0;
                let mut w = 0;
                while w < nwin16 {
                    for g in 0..num_bands {
                        let band = &pch.band[w + g];
                        if band.avoid_holes != AH_ACTIVE {
                            pe_no_ah += band.pe;
                            a += band.pe_const;
                            active_lines += band.active_lines;
                        }
                    }
                    w += 16;
                }
                let desired_pe_no_ah = ffmax(desired_pe - (pe - pe_no_ah), 0.0);
                if active_lines > 0.0 {
                    reduction = calc_reduction_3gpp(a, desired_pe_no_ah, pe_no_ah, active_lines);
                }
                pe = 0.0;
                let mut w = 0;
                while w < nwin16 {
                    for g in 0..num_bands {
                        let band = &mut pch.band[w + g];
                        if active_lines > 0.0 {
                            band.thr = calc_reduced_thr_3gpp(band, coeffs[g].min_snr, reduction);
                        }
                        pe += calc_pe_3gpp(band);
                        band.norm_fac = if band.thr > 0.0 {
                            band.active_lines / band.thr
                        } else {
                            0.0
                        };
                        norm_fac += band.norm_fac;
                    }
                    w += 16;
                }
                delta_pe = desired_pe - pe;
                if delta_pe.abs() > 0.05 * desired_pe {
                    break;
                }
            }
            if pe < 1.15 * desired_pe {
                norm_fac = if norm_fac != 0.0 { 1.0 / norm_fac } else { 0.0 };
                let mut w = 0;
                while w < nwin16 {
                    for g in 0..num_bands {
                        let band = &mut pch.band[w + g];
                        if band.active_lines > 0.5 {
                            let delta_sfb_pe = band.norm_fac * norm_fac * delta_pe;
                            let mut thr = band.thr;
                            thr *= (delta_sfb_pe / band.active_lines).exp2();
                            if thr > coeffs[g].min_snr * band.energy && band.avoid_holes == AH_INACTIVE {
                                thr = ffmax(band.thr, coeffs[g].min_snr * band.energy);
                            }
                            band.thr = thr;
                        }
                    }
                    w += 16;
                }
            } else {
                let mut g = num_bands;
                while pe > desired_pe && g > 0 {
                    g -= 1;
                    let mut w = 0;
                    while w < nwin16 {
                        let band = &mut pch.band[w + g];
                        if band.avoid_holes != AH_NONE && coeffs[g].min_snr < PSY_SNR_1DB {
                            coeffs[g].min_snr = PSY_SNR_1DB;
                            band.thr = band.energy * PSY_SNR_1DB;
                            pe += band.active_lines * 1.5 - band.pe;
                        }
                        w += 16;
                    }
                }
            }
        }
        if let Some(out) = self.ch.get_mut(channel) {
            let mut w = 0;
            while w < nwin16 {
                for g in 0..num_bands {
                    let band = &pch.band[w + g];
                    let psy_band = &mut out.psy_bands[w + g];
                    psy_band.threshold = band.thr;
                    psy_band.energy = band.energy;
                    psy_band.spread = band.active_lines * 2.0 / bs(g) as f32;
                    psy_band.bits = c_f2i(pe_to_bits(band.pe));
                }
                w += 16;
            }
        }
        pch.prev_band = pch.band;
    }
}

fn calc_pe_3gpp(band: &mut AacPsyBand) -> f32 {
    band.pe = 0.0;
    band.pe_const = 0.0;
    band.active_lines = 0.0;
    if band.energy > band.thr {
        let mut a = band.energy.log2();
        let mut pe = a - band.thr.log2();
        band.active_lines = band.nz_lines;
        if pe < PSY_3GPP_C1 {
            pe = pe * PSY_3GPP_C3 + PSY_3GPP_C2;
            a = a * PSY_3GPP_C3 + PSY_3GPP_C2;
            band.active_lines *= PSY_3GPP_C3;
        }
        band.pe = pe * band.nz_lines;
        band.pe_const = a * band.nz_lines;
    }
    band.pe
}

fn calc_reduction_3gpp(a: f32, desired_pe: f32, pe: f32, active_lines: f32) -> f32 {
    if active_lines == 0.0 {
        return 0.0;
    }
    let thr_avg = ((a - pe) / (4.0 * active_lines)).exp2();
    let reduction = ((a - desired_pe) / (4.0 * active_lines)).exp2() - thr_avg;
    ffmax(reduction, 0.0)
}

fn calc_reduced_thr_3gpp(band: &mut AacPsyBand, min_snr: f32, reduction: f32) -> f32 {
    let mut thr = band.thr;
    if band.energy > thr {
        thr = thr.sqrt();
        thr = thr.sqrt() + reduction;
        thr *= thr;
        thr *= thr;
        if thr > band.energy * min_snr && band.avoid_holes != AH_NONE {
            thr = ffmax(band.thr, band.energy * min_snr);
            band.avoid_holes = AH_ACTIVE;
        }
    }
    thr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutoff_from_bitrate_matches_the_macro() {
        // 128 kb/s stereo at 48 kHz: per channel 64000 -> min(max(12800, 24500), 19000, 16000, 22000, 24000)
        assert_eq!(aac_cutoff_from_bitrate(128_000, 2, 48_000), 16_000);
        assert_eq!(aac_cutoff_from_bitrate(0, 2, 44_100), 22_050);
    }

    #[test]
    fn attack_threshold_picks_the_nearer_row() {
        assert_eq!(lame_calc_attack_threshold(64), 7.40);
        assert_eq!(lame_calc_attack_threshold(500), 6.20);
    }
}
