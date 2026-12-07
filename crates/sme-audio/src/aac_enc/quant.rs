// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2008-2009 Konstantin Shishkov
// Copyright (C) 2015 Rostislav Pehlivanov
// Copyright (C) 2015 Claudio Freire
// Copyright (c) Stratos Contributors. Modified: ported to Rust (C path only), 2026-11-06.
// Derived from: ffmpeg/libavcodec/aaccoder.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aacenc_utils.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aacencdsp.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aacenc_quantization.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aacenc_quantization_misc.h @ 1041abdc962f
//! Quantisation of one scalefactor band and its rate-distortion cost (`quantize_and_encode_band_cost_template` with
//! its codebook variants), the per-frame cost cache, and the small helpers of `aacenc_utils.h`. Only the portable C
//! versions of `abs_pow34` and `quant_bands` are ported (`aacencdsp.h`); FFmpeg's SIMD versions are not translated.

use super::arr::Arr;
use super::bits::BitWriter;
use super::tables::{CODEBOOK_VECTORS, SPECTRAL_BITS, SPECTRAL_CODES};
use super::{
    ESC_BT, INTENSITY_BT, INTENSITY_BT2, NOISE_BT, POW_SF2_ZERO, RESERVED_BT, SCALE_DIV_512, SCALE_MAX_DIFF,
    SCALE_ONE_POS, Sce, Tables, c_f2i, ffmax, ffmin,
};

/// `ROUND_STANDARD`.
pub const ROUND_STANDARD: f32 = 0.4054;
/// `ROUND_TO_ZERO`.
pub const ROUND_TO_ZERO: f32 = 0.1054;
/// `C_QUANT`.
const C_QUANT: f32 = 0.4054;

/// `aac_cb_range`.
pub const CB_RANGE: [u8; 12] = [0, 3, 3, 3, 3, 9, 9, 8, 8, 13, 13, 17];
/// `aac_cb_maxval`.
pub const CB_MAXVAL: [u8; 12] = [0, 1, 1, 2, 2, 4, 4, 7, 7, 12, 12, 16];
/// `aac_maxval_cb`.
const MAXVAL_CB: [u8; 14] = [0, 1, 3, 5, 5, 7, 7, 7, 9, 9, 9, 9, 9, 11];

/// `pos_pow34`.
pub fn pos_pow34(a: f32) -> f32 {
    (a * a.sqrt()).sqrt()
}

/// `quant`: the absolute quantised value.
fn quant(coef: f32, q: f32, rounding: f32) -> i32 {
    let a = coef * q;
    c_f2i((a * a.sqrt()).sqrt() + rounding)
}

/// `abs_pow34_v` (the C version).
pub fn abs_pow34(out: &mut [f32], input: &[f32]) {
    for (o, &i) in out.iter_mut().zip(input) {
        let a = i.abs();
        *o = (a * a.sqrt()).sqrt();
    }
}

/// `quantize_bands` (the C version).
fn quantize_bands(out: &mut [i32], input: &[f32], scaled: &[f32], signed: bool, maxval: i32, q34: f32, rounding: f32) {
    for ((o, &i), &s) in out.iter_mut().zip(input).zip(scaled) {
        let qc = s * q34;
        let mut tmp = c_f2i(ffmin(qc + rounding, maxval as f32));
        if signed && i < 0.0 {
            tmp = -tmp;
        }
        *o = tmp;
    }
}

/// `find_max_val`.
pub fn find_max_val(group_len: usize, swb_size: usize, scaled: &[f32]) -> f32 {
    let mut maxval = 0.0_f32;
    for w2 in 0..group_len {
        for i in 0..swb_size {
            maxval = ffmax(maxval, scaled.get(w2 * 128 + i).copied().unwrap_or(0.0));
        }
    }
    maxval
}

/// `find_min_book`.
pub fn find_min_book(tables: &Tables, maxval: f32, sf: i32) -> i32 {
    let q34 = tables.pow34sf(POW_SF2_ZERO - sf + SCALE_ONE_POS - SCALE_DIV_512);
    let qmaxval = c_f2i(maxval * q34 + C_QUANT);
    if qmaxval >= MAXVAL_CB.len() as i32 || qmaxval < 0 {
        // A negative index cannot happen for the non-negative inputs FFmpeg passes; 11 keeps it safe.
        11
    } else {
        i32::from(MAXVAL_CB.get(qmaxval as usize).copied().unwrap_or(11))
    }
}

/// `ff_fast_powf`.
fn fast_powf(x: f32, y: f32) -> f32 {
    (x.ln() * y).exp()
}

/// `find_form_factor`.
pub fn find_form_factor(group_len: usize, swb_size: usize, thresh: f32, scaled: &[f32], nzslope: f32) -> f32 {
    let iswb_size = 1.0_f32 / swb_size as f32;
    let iswb_sizem1 = 1.0_f32 / (swb_size as f32 - 1.0);
    let ethresh = thresh;
    let mut form = 0.0_f32;
    let mut weight = 0.0_f32;
    let at = |i: usize| scaled.get(i).copied().unwrap_or(0.0);
    for w2 in 0..group_len {
        let mut e = 0.0_f32;
        let mut e2 = 0.0_f32;
        let mut var = 0.0_f32;
        let mut maxval = 0.0_f32;
        let mut nzl = 0.0_f32;
        for i in 0..swb_size {
            let mut s = at(w2 * 128 + i).abs();
            maxval = ffmax(maxval, s);
            e += s;
            s *= s;
            e2 += s;
            if s >= ethresh {
                nzl += 1.0;
            } else if nzslope == 2.0 {
                nzl += (s / ethresh) * (s / ethresh);
            } else {
                nzl += fast_powf(s / ethresh, nzslope);
            }
        }
        if e2 > thresh {
            e *= iswb_size;
            for i in 0..swb_size {
                let d = at(w2 * 128 + i).abs() - e;
                var += d * d;
            }
            var = (var * iswb_sizem1).sqrt();
            e2 *= iswb_size;
            let frm = e / ffmin(e + 4.0 * var, maxval);
            form += e2 * frm.sqrt() / ffmax(0.5, nzl);
            weight += e2;
        }
    }
    if weight > 0.0 { form / weight } else { 1.0 }
}

/// `av_clip_uint8` of an int.
fn clip_uint8(a: i32) -> u8 {
    a.clamp(0, 255) as u8
}

/// `coef2minsf`.
pub fn coef2minsf(coef: f32) -> u8 {
    clip_uint8(c_f2i(
        coef.log2() * 4.0 - 69.0 + SCALE_ONE_POS as f32 - SCALE_DIV_512 as f32,
    ))
}

/// `quant_array_idx`.
pub fn quant_array_idx(val: f32, arr: &[f32]) -> usize {
    let mut index = 0;
    let mut quant_min_err = f32::INFINITY;
    for (i, &a) in arr.iter().enumerate() {
        let error = (val - a) * (val - a);
        if error < quant_min_err {
            quant_min_err = error;
            index = i;
        }
    }
    index
}

/// `bval2bmax`.
pub fn bval2bmax(b: f32) -> f32 {
    0.001 + 0.0035 * (b * b * b) / (15.5 * 15.5 * 15.5)
}

/// `ff_init_nextband_map`.
pub fn init_nextband_map(sce: &Sce, nextband: &mut Arr<u8, 128>) {
    let mut prevband = 0_u8;
    for (g, n) in nextband.iter_mut().enumerate() {
        *n = g as u8;
    }
    let mut w = 0;
    while w < sce.ics.num_windows {
        for g in 0..sce.ics.num_swb {
            let b = w * 16 + g;
            if sce.zeroes[b] == 0 && sce.band_type[b] < RESERVED_BT {
                nextband[usize::from(prevband)] = b as u8;
                prevband = b as u8;
            }
        }
        w += sce.ics.group_len(w);
    }
    nextband[usize::from(prevband)] = prevband;
}

/// `ff_sfdelta_can_remove_band`.
pub fn sfdelta_can_remove_band(sce: &Sce, nextband: &Arr<u8, 128>, prev_sf: i32, band: usize) -> bool {
    let next = sce.sf_idx[usize::from(nextband[band & 127])];
    prev_sf >= 0 && next >= prev_sf - SCALE_MAX_DIFF && next <= prev_sf + SCALE_MAX_DIFF
}

/// `ff_sfdelta_can_replace`.
pub fn sfdelta_can_replace(sce: &Sce, nextband: &Arr<u8, 128>, prev_sf: i32, new_sf: i32, band: usize) -> bool {
    let next = sce.sf_idx[usize::from(nextband[band & 127])];
    new_sf >= prev_sf - SCALE_MAX_DIFF
        && new_sf <= prev_sf + SCALE_MAX_DIFF
        && next >= new_sf - SCALE_MAX_DIFF
        && next <= new_sf + SCALE_MAX_DIFF
}

/// `lcg_random`.
pub fn lcg_random(previous: i32) -> i32 {
    (previous as u32).wrapping_mul(1_664_525).wrapping_add(1_013_904_223) as i32
}

/// One memoised band cost (`AACQuantizeBandCostCacheEntry`).
#[derive(Debug, Clone, Copy, Default)]
struct CacheEntry {
    rd: f32,
    energy: f32,
    bits: i32,
    cb: i8,
    rtz: i8,
    generation: u16,
}

/// Scratch shared by every quantisation: the quantised values of one band and the cost cache.
pub struct QuantState {
    /// `s->qcoefs`.
    qcoefs: Arr<i32, 96>,
    /// `s->quantize_band_cost_cache`: 256 scalefactors by 128 bands.
    cache: Vec<CacheEntry>,
    /// `s->quantize_band_cost_cache_generation`.
    generation: u16,
}

impl Default for QuantState {
    fn default() -> Self {
        Self {
            qcoefs: Arr::new(0),
            cache: vec![CacheEntry::default(); 256 * 128],
            generation: 0,
        }
    }
}

impl QuantState {
    /// `ff_quantize_band_cost_cache_init`.
    pub fn cache_init(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.cache.fill(CacheEntry::default());
            self.generation = 1;
        }
    }
}

/// The codebook variant of the template (`BT_ZERO`, `BT_UNSIGNED`, ... of the macro list).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Zero,
    Squad,
    Uquad,
    Spair,
    Upair,
    Esc,
    Noise,
    Stereo,
}

fn variant(cb: i32) -> Variant {
    match cb {
        1 | 2 => Variant::Squad,
        3 | 4 => Variant::Uquad,
        5 | 6 => Variant::Spair,
        7..=10 => Variant::Upair,
        ESC_BT => Variant::Esc,
        NOISE_BT => Variant::Noise,
        INTENSITY_BT2 | INTENSITY_BT => Variant::Stereo,
        // 0, and the codebook 12 FFmpeg asserts never reaches here
        _ => Variant::Zero,
    }
}

/// Inputs of one band cost.
pub struct BandCost<'a> {
    /// `in`: the coefficients.
    pub input: &'a [f32],
    /// `scaled`: their `abs_pow34`, or `None` to compute it.
    pub scaled: Option<&'a [f32]>,
    /// `size`.
    pub size: usize,
    /// `scale_idx`.
    pub scale_idx: i32,
    /// `cb`.
    pub cb: i32,
    /// `lambda`.
    pub lambda: f32,
    /// `uplim`.
    pub uplim: f32,
}

impl<'a> BandCost<'a> {
    /// A cost with precomputed `scaled` values and no upper limit.
    pub fn scaled(input: &'a [f32], scaled: &'a [f32], size: usize, scale_idx: i32, cb: i32, lambda: f32) -> Self {
        Self {
            input,
            scaled: Some(scaled),
            size,
            scale_idx,
            cb,
            lambda,
            uplim: f32::INFINITY,
        }
    }
}

/// The cost's side results.
#[derive(Default, Clone, Copy)]
pub struct CostOut {
    /// `*bits`.
    pub bits: i32,
    /// `*energy`.
    pub energy: f32,
}

/// `ff_quantize_and_encode_band_cost` (with `rtz` choosing the `_rtz_arr` table for the escape codebook): the
/// distortion times `lambda` plus the bits, `uplim` once the running cost reaches it. With `pb` the band is written,
/// with `out` the quantised values are stored.
pub fn band_cost(
    q: &mut QuantState,
    tables: &Tables,
    p: &BandCost<'_>,
    mut pb: Option<&mut BitWriter>,
    mut out: Option<&mut [f32]>,
    rtz: bool,
) -> (f32, CostOut) {
    let v = variant(p.cb);
    let rounding = if rtz && v == Variant::Esc {
        ROUND_TO_ZERO
    } else {
        ROUND_STANDARD
    };
    // The escape variant always runs with the escape codebook (`BT_ESC ? ESC_BT : cb`).
    let cb = if v == Variant::Esc { ESC_BT } else { p.cb };
    let size = p.size.min(p.input.len()).min(96);
    let input = p.input.get(..size).unwrap_or(&[]);
    let q_idx = POW_SF2_ZERO - p.scale_idx + SCALE_ONE_POS - SCALE_DIV_512;
    let qv = tables.pow2sf(q_idx);
    let q34 = tables.pow34sf(q_idx);
    let iq = tables.pow2sf(POW_SF2_ZERO + p.scale_idx - SCALE_ONE_POS + SCALE_DIV_512);
    let clipped_escape = 165140.0_f32 * iq;
    let mut cost = 0.0_f32;
    let mut qenergy = 0.0_f32;
    let pair = matches!(v, Variant::Spair | Variant::Upair | Variant::Esc);
    let unsigned = matches!(v, Variant::Uquad | Variant::Upair | Variant::Esc);
    let dim = if pair { 2 } else { 4 };
    let mut resbits = 0_i32;

    if matches!(v, Variant::Zero | Variant::Noise | Variant::Stereo) {
        for &x in input {
            cost += x * x;
        }
        if let Some(out) = out.as_deref_mut() {
            for o in out.iter_mut().take(size) {
                *o = 0.0;
            }
        }
        return (
            cost * p.lambda,
            CostOut {
                bits: 0,
                energy: qenergy,
            },
        );
    }
    let mut scratch: Arr<f32, 96> = Arr::new(0.0);
    let scaled: &[f32] = match p.scaled {
        Some(s) => s,
        None => {
            abs_pow34(&mut scratch[..size], input);
            &scratch[..size]
        }
    };
    let cbu = usize::try_from(cb).unwrap_or(0).min(11);
    let maxval = i32::from(CB_MAXVAL.get(cbu).copied().unwrap_or(0));
    quantize_bands(&mut q.qcoefs[..size], input, scaled, !unsigned, maxval, q34, rounding);
    let off = if unsigned { 0 } else { maxval };
    let range = i32::from(CB_RANGE.get(cbu).copied().unwrap_or(0));
    let book = cbu.wrapping_sub(1);
    let (Some(&book_bits), Some(&book_codes), Some(&vectors)) = (
        SPECTRAL_BITS.get(book),
        SPECTRAL_CODES.get(book),
        CODEBOOK_VECTORS.get(book),
    ) else {
        return (
            cost,
            CostOut {
                bits: 0,
                energy: qenergy,
            },
        );
    };
    let esc = v == Variant::Esc;
    let mut i = 0;
    while i < size {
        let mut curidx = 0_i32;
        for j in 0..dim {
            curidx *= range;
            curidx += q.qcoefs[i + j] + off;
        }
        let ci = usize::try_from(curidx).unwrap_or(0);
        let mut curbits = i32::from(book_bits.get(ci).copied().unwrap_or(0));
        let vec_at = |j: usize| vectors.get(ci * dim + j).copied().unwrap_or(0.0);
        let inp = |j: usize| input.get(i + j).copied().unwrap_or(0.0);
        let mut rd = 0.0_f32;
        if unsigned {
            for j in 0..dim {
                let t = inp(j).abs();
                let quantized;
                if esc && vec_at(j) == 64.0 {
                    if t >= clipped_escape {
                        quantized = clipped_escape;
                        curbits += 21;
                    } else {
                        let c = clip_uintp2(quant(t, qv, rounding), 13);
                        quantized = c as f32 * super::libm::cbrtf(c as f32) * iq;
                        curbits += av_log2(c as u32) * 2 - 4 + 1;
                    }
                } else {
                    quantized = vec_at(j) * iq;
                }
                let di = t - quantized;
                if let Some(o) = out.as_deref_mut().and_then(|out| out.get_mut(i + j)) {
                    *o = if inp(j) >= 0.0 { quantized } else { -quantized };
                }
                if vec_at(j) != 0.0 {
                    curbits += 1;
                }
                qenergy += quantized * quantized;
                rd += di * di;
            }
        } else {
            for j in 0..dim {
                let quantized = vec_at(j) * iq;
                qenergy += quantized * quantized;
                if let Some(o) = out.as_deref_mut().and_then(|out| out.get_mut(i + j)) {
                    *o = quantized;
                }
                rd += (inp(j) - quantized) * (inp(j) - quantized);
            }
        }
        cost += rd * p.lambda + curbits as f32;
        resbits += curbits;
        if cost >= p.uplim {
            return (
                p.uplim,
                CostOut {
                    bits: resbits,
                    energy: qenergy,
                },
            );
        }
        if let Some(pb) = pb.as_deref_mut() {
            pb.put(
                u32::from(book_bits.get(ci).copied().unwrap_or(0)),
                u32::from(book_codes.get(ci).copied().unwrap_or(0)),
            );
            if unsigned {
                for j in 0..dim {
                    if vec_at(j) != 0.0 {
                        pb.put(1, u32::from(inp(j) < 0.0));
                    }
                }
            }
            if esc {
                for j in 0..2 {
                    if vec_at(j) == 64.0 {
                        let coef = quant(inp(j).abs(), qv, rounding).clamp(16, (1 << 13) - 1);
                        let len = av_log2(coef as u32) as u32;
                        pb.put(len - 4 + 1, (1_u32 << (len - 4 + 1)) - 2);
                        pb.put_signed(len, coef);
                    }
                }
            }
        }
        i += dim;
    }
    (
        cost,
        CostOut {
            bits: resbits,
            energy: qenergy,
        },
    )
}

/// The bits and energy are only written when the C code reaches its end; on an early `uplim` return they are not.
/// [`band_cost`] returns them anyway; callers that pass `uplim = INFINITY` (every caller in the encoder) see the same.
///
/// `quantize_band_cost`.
pub fn quantize_band_cost(q: &mut QuantState, tables: &Tables, p: &BandCost<'_>) -> (f32, CostOut) {
    band_cost(q, tables, p, None, None, false)
}

/// `quantize_band_cost_cached`: the cost of band `w * 16 + g` at `p.scale_idx`, from the cache when this frame's
/// generation already holds it for the same codebook and rounding.
pub fn quantize_band_cost_cached(
    q: &mut QuantState,
    tables: &Tables,
    w: usize,
    g: usize,
    p: &BandCost<'_>,
    rtz: bool,
) -> (f32, CostOut) {
    let si = usize::try_from(p.scale_idx).unwrap_or(0).min(255);
    let idx = si * 128 + ((w * 16 + g) & 127);
    let generation = q.generation;
    let hit = q
        .cache
        .get(idx)
        .is_some_and(|e| e.generation == generation && i32::from(e.cb) == p.cb && (e.rtz != 0) == rtz);
    if !hit {
        let (rd, out) = quantize_band_cost(q, tables, p);
        if let Some(e) = q.cache.get_mut(idx) {
            *e = CacheEntry {
                rd,
                energy: out.energy,
                bits: out.bits,
                cb: p.cb as i8,
                rtz: i8::from(rtz),
                generation,
            };
        }
    }
    q.cache.get(idx).map_or((0.0, CostOut::default()), |e| {
        (
            e.rd,
            CostOut {
                bits: e.bits,
                energy: e.energy,
            },
        )
    })
}

/// `av_clip_uintp2`.
fn clip_uintp2(a: i32, p: u32) -> i32 {
    let max = (1_i32 << p) - 1;
    a.clamp(0, max)
}

/// `av_log2` of a positive value (0 for 0).
fn av_log2(v: u32) -> i32 {
    if v == 0 { 0 } else { 31 - v.leading_zeros() as i32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcg_random_matches_the_c_generator() {
        assert_eq!(
            lcg_random(0x1f2e_3d4c),
            (0x1f2e_3d4c_u32.wrapping_mul(1_664_525).wrapping_add(1_013_904_223)) as i32
        );
    }

    #[test]
    fn quant_array_idx_picks_the_nearest() {
        assert_eq!(quant_array_idx(0.5, &[0.0, 0.4, 0.9]), 1);
    }

    #[test]
    fn av_log2_of_powers() {
        assert_eq!(av_log2(1), 0);
        assert_eq!(av_log2(16), 4);
        assert_eq!(av_log2(8191), 12);
    }
}
