// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2015 Rostislav Pehlivanov
// Copyright (c) 2006  Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported to Rust (C path only), 2026-11-06.
// Derived from: ffmpeg/libavcodec/aacenc_tns.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/lpc.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/lpc_functions.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aacenctab.h @ 1041abdc962f
//! Temporal noise shaping for the AAC encoder: the LPC search on the spectrum (`ff_aac_search_for_tns` with
//! `ff_lpc_calc_ref_coefs_f`), the filter (`ff_aac_apply_tns`) and its bitstream (`ff_aac_encode_tns_info`). The
//! autocorrelation is the portable C version (`lpc_compute_autocorr_c`), not FFmpeg's SIMD one.

use super::arr::Arr;
use super::bits::BitWriter;
use super::quant::quant_array_idx;
use super::tables::TNS_TMP2_MAP_0_4;
use super::{Ctx, EIGHT_SHORT_SEQUENCE, LONG_START_SEQUENCE, LONG_STOP_SEQUENCE, Sce, TNS_MAX_ORDER};

/// `TNS_GAIN_THRESHOLD_LOW`.
const TNS_GAIN_THRESHOLD_LOW: f32 = 1.4;
/// `MAX_LPC_ORDER`.
const MAX_LPC_ORDER: usize = 32;
/// Autocorrelation lags kept (`MAX_LPC_ORDER + 1`).
const AUTOC_LEN: usize = MAX_LPC_ORDER + 1;
/// Zero samples kept before the windowed data (`FFALIGN(max_order, 4)` in `ff_lpc_init`): the autocorrelation reads
/// one sample before the start.
const LPC_PAD: usize = 20;
/// `tns_min_sfb_long`.
const TNS_MIN_SFB_LONG: [u8; 16] = [12, 13, 15, 16, 17, 20, 25, 26, 24, 28, 30, 31, 31, 31, 31, 31];
/// `tns_min_sfb_short`.
const TNS_MIN_SFB_SHORT: [u8; 16] = [2, 2, 2, 3, 3, 4, 6, 6, 8, 10, 10, 12, 12, 12, 12, 12];

/// `compress_coeffs` with 4-bit coefficients.
fn compress_coeffs(coef: &mut [i32]) -> bool {
    let (low_idx, shift_val, high_idx) = (4, 8, 11);
    if coef.iter().any(|&c| c >= low_idx && c <= high_idx) {
        return false;
    }
    for c in coef.iter_mut() {
        if *c > high_idx {
            *c -= shift_val;
        }
    }
    true
}

/// `ff_aac_encode_tns_info`.
pub(crate) fn encode_tns_info(pb: &mut BitWriter, sce: &mut Sce) {
    if !sce.tns.present {
        return;
    }
    let is8 = u32::from(sce.ics.window_sequence[0] == EIGHT_SHORT_SEQUENCE);
    let c_bits = 1_u32;
    for i in 0..sce.ics.num_windows.min(8) {
        let tns = &mut sce.tns;
        pb.put(2 - is8, tns.n_filt[i] as u32);
        if tns.n_filt[i] == 0 {
            continue;
        }
        pb.put(1, c_bits);
        for filt in 0..tns.n_filt[i].min(4) {
            pb.put(6 - 2 * is8, tns.length[i][filt] as u32);
            pb.put(5 - 2 * is8, tns.order[i][filt] as u32);
            let order = tns.order[i][filt].min(TNS_MAX_ORDER);
            if order == 0 {
                continue;
            }
            pb.put(1, tns.direction[i][filt]);
            let compress = compress_coeffs(&mut tns.coef_idx[i][filt][..order]);
            pb.put(1, u32::from(compress));
            let coef_len = c_bits + 3 - u32::from(compress);
            for &c in &tns.coef_idx[i][filt][..order] {
                pb.put_signed(coef_len, c);
            }
        }
    }
}

/// `compute_lpc_coefs` with `normalize = 0`, `lpc_stride = 0`, `fail = 0` (float): reflection to direct-form.
fn compute_lpc_coefs(refl: &[f32], max_order: usize, lpc: &mut Arr<f32, TNS_MAX_ORDER>) {
    for i in 0..max_order.min(TNS_MAX_ORDER) {
        let r = -refl.get(i).copied().unwrap_or(0.0);
        lpc[i] = r;
        for j in 0..(i + 1) >> 1 {
            let f = lpc[j];
            let b = lpc[i - 1 - j];
            lpc[j] = f + r * b;
            lpc[i - 1 - j] = b + r * f;
        }
    }
}

/// `ff_aac_apply_tns`.
pub(crate) fn apply_tns(sce: &mut Sce) {
    let ics = &sce.ics;
    let mmm = ics.tns_max_bands.min(ics.max_sfb);
    let mut lpc: Arr<f32, TNS_MAX_ORDER> = Arr::new(0.0);
    for w in 0..ics.num_windows.min(8) {
        let mut bottom = ics.num_swb;
        for filt in 0..sce.tns.n_filt[w].min(4) {
            let top = bottom;
            bottom = top.saturating_sub(sce.tns.length[w][filt]);
            let order = sce.tns.order[w][filt].min(TNS_MAX_ORDER);
            if order == 0 {
                continue;
            }
            compute_lpc_coefs(sce.tns.coef[w][filt].as_slice(), order, &mut lpc);
            let mut start = ics.swb_off(bottom.min(mmm)) as isize;
            let end = ics.swb_off(top.min(mmm)) as isize;
            let size = end - start;
            if size <= 0 {
                continue;
            }
            let inc: isize = if sce.tns.direction[w][filt] != 0 {
                start = end - 1;
                -1
            } else {
                1
            };
            start += (w * 128) as isize;
            for m in 0..size {
                for i in 1..=(m as usize).min(order) {
                    let src = start - i as isize * inc;
                    let p = usize::try_from(src)
                        .ok()
                        .and_then(|s| sce.pcoeffs.as_slice().get(s))
                        .copied()
                        .unwrap_or(0.0);
                    if let Some(c) = usize::try_from(start)
                        .ok()
                        .and_then(|s| sce.coeffs.as_mut_slice().get_mut(s))
                    {
                        *c += lpc[i - 1] * p;
                    }
                }
                start += inc;
            }
        }
    }
}

/// `lpc_compute_autocorr_c` over `data[LPC_PAD..LPC_PAD + len]` (with zeros before it).
fn compute_autocorr(data: &[f64], len: usize, lag: usize, autoc: &mut Arr<f64, AUTOC_LEN>) {
    let d = |i: isize| -> f64 {
        usize::try_from(i + LPC_PAD as isize)
            .ok()
            .and_then(|k| data.get(k))
            .copied()
            .unwrap_or(0.0)
    };
    let len = len as isize;
    let mut j = 0;
    while j < lag {
        let mut sum0 = 1.0_f64;
        let mut sum1 = 1.0_f64;
        let ji = j as isize;
        for i in ji..len {
            sum0 += d(i) * d(i - ji);
            sum1 += d(i) * d(i - ji - 1);
        }
        autoc[j] = sum0;
        autoc[j + 1] = sum1;
        j += 2;
    }
    if j == lag {
        let mut sum = 1.0_f64;
        let ji = j as isize;
        for i in ji - 1..len {
            sum += d(i) * d(i - ji);
        }
        autoc[j] = sum;
    }
}

/// `compute_ref_coefs` (Schur recursion, float build).
fn compute_ref_coefs(
    autoc: &Arr<f64, AUTOC_LEN>,
    max_order: usize,
    refl: &mut Arr<f64, MAX_LPC_ORDER>,
    error: &mut Arr<f64, AUTOC_LEN>,
) {
    let mut gen0: Arr<f64, MAX_LPC_ORDER> = Arr::new(0.0);
    let mut gen1: Arr<f64, MAX_LPC_ORDER> = Arr::new(0.0);
    for i in 0..max_order {
        gen0[i] = autoc[i + 1];
        gen1[i] = autoc[i + 1];
    }
    let mut err = autoc[0];
    refl[0] = -gen1[0] / if err != 0.0 { err } else { 1.0 };
    err += gen1[0] * refl[0];
    error[0] = err;
    for i in 1..max_order {
        for j in 0..max_order - i {
            gen1[j] = gen1[j + 1] + refl[i - 1] * gen0[j];
            gen0[j] += gen1[j + 1] * refl[i - 1];
        }
        refl[i] = -gen1[0] / if err != 0.0 { err } else { 1.0 };
        err += gen1[0] * refl[i];
        error[i] = err;
    }
}

/// `ff_lpc_calc_ref_coefs_f`: Hann-windowed reflection coefficients of `samples`, returns the prediction gain (NaN
/// when the error is zero).
fn calc_ref_coefs_f(buf: &mut [f64], samples: &[f32], order: usize, refl: &mut Arr<f64, MAX_LPC_ORDER>) -> f64 {
    let len = samples.len();
    let order = order.min(MAX_LPC_ORDER - 1);
    if len < 2 || buf.len() < LPC_PAD + len {
        return f64::NAN;
    }
    let a = 0.5_f64;
    let b = 1.0 - a;
    for i in 0..=len / 2 {
        let weight = a - b * ((2.0 * std::f64::consts::PI * i as f64) / (len - 1) as f64).cos();
        let s = |k: usize| f64::from(samples.get(k).copied().unwrap_or(0.0));
        if let Some(v) = buf.get_mut(LPC_PAD + i) {
            *v = weight * s(i);
        }
        if let Some(v) = buf.get_mut(LPC_PAD + len - 1 - i) {
            *v = weight * s(len - 1 - i);
        }
    }
    let mut autoc: Arr<f64, AUTOC_LEN> = Arr::new(0.0);
    let mut error: Arr<f64, AUTOC_LEN> = Arr::new(0.0);
    compute_autocorr(buf, len, order, &mut autoc);
    let signal = autoc[0];
    compute_ref_coefs(&autoc, order, refl, &mut error);
    let mut avg_err = 0.0_f64;
    for &e in error.iter().take(order) {
        avg_err = (avg_err + e) / 2.0;
    }
    if avg_err != 0.0 { signal / avg_err } else { f64::NAN }
}

/// `ff_aac_search_for_tns`.
pub(crate) fn search_for_tns(ctx: &mut Ctx, sce: &mut Sce) {
    let ics = &sce.ics;
    let mmm = ics.tns_max_bands.min(ics.max_sfb);
    let is8 = ics.window_sequence[0] == EIGHT_SHORT_SEQUENCE;
    let min_sfb = if is8 { &TNS_MIN_SFB_SHORT } else { &TNS_MIN_SFB_LONG };
    let sfb_start = usize::from(min_sfb.get(ctx.sr_index).copied().unwrap_or(0)).min(mmm);
    let sfb_end = ics.num_swb.min(mmm);
    let order: usize = if is8 { 7 } else { 12 };
    let slant = match ics.window_sequence[0] {
        LONG_STOP_SEQUENCE => 1,
        LONG_START_SEQUENCE => 0,
        _ => 2,
    };
    let sfb_len = sfb_end as isize - sfb_start as isize;
    let coef_start = ics.swb_off(sfb_start);
    let coef_len = ics.swb_off(sfb_end) as isize - coef_start as isize;
    let n_filt: usize = if is8 { 1 } else { 2 };
    if coef_len <= 0 || sfb_len <= 0 {
        sce.tns.present = false;
        return;
    }
    let sfb_len = sfb_len as usize;
    let coef_len = coef_len as usize;
    let high = f64::from(1.16_f32 * TNS_GAIN_THRESHOLD_LOW);
    let mut count = 0;
    for w in 0..sce.ics.num_windows.min(8) {
        let mut en: Arr<f32, 4> = Arr::new(0.0);
        let band_energy = |g: usize| -> f32 {
            ctx.psy
                .ch
                .get(ctx.cur_channel)
                .and_then(|c| c.psy_bands.as_slice().get(w * 16 + g))
                .map_or(0.0, |b| b.energy)
        };
        let mut g = sfb_start;
        if n_filt == 2 {
            while g < sce.ics.num_swb && g <= sfb_end {
                if g > sfb_start + sfb_len / 2 {
                    en[1] += band_energy(g); // End
                } else {
                    en[0] += band_energy(g); // Start
                }
                g += 1;
            }
            en[2] = en[0];
        } else {
            // One filter (eight short windows): three segments, as `ff_aac_search_for_tns` does for any other count.
            while g < sce.ics.num_swb && g <= sfb_end {
                if g > sfb_start + sfb_len / 2 + sfb_len / 4 {
                    en[2] += band_energy(g); // End
                } else if g + sfb_len / 4 > sfb_start + sfb_len / 2 {
                    en[1] += band_energy(g); // Middle
                } else {
                    en[0] += band_energy(g); // Start
                }
                g += 1;
            }
            en[3] = en[0];
        }
        let mut coefs: Arr<f64, MAX_LPC_ORDER> = Arr::new(0.0);
        let off = w * 128 + coef_start;
        let Some(samples) = sce.coeffs.as_slice().get(off..off + coef_len) else {
            continue;
        };
        let gain = calc_ref_coefs_f(&mut ctx.lpc_buf, samples, order, &mut coefs);
        if !gain.is_finite() || gain < f64::from(TNS_GAIN_THRESHOLD_LOW) || gain > high {
            continue;
        }
        let tns = &mut sce.tns;
        tns.n_filt[w] = n_filt;
        let mut oc_start = 0;
        for g in 0..n_filt {
            tns.direction[w][g] = if slant != 2 {
                slant
            } else {
                u32::from(en[g] < en[g + 1])
            };
            let ord = order / n_filt;
            tns.order[w][g] = ord;
            tns.length[w][g] = sfb_len / n_filt;
            for i in 0..ord {
                let idx = quant_array_idx(coefs[oc_start + i] as f32, &TNS_TMP2_MAP_0_4);
                tns.coef_idx[w][g][i] = idx as i32;
                tns.coef[w][g][i] = TNS_TMP2_MAP_0_4.get(idx).copied().unwrap_or(0.0);
            }
            oc_start += ord;
        }
        count += 1;
    }
    sce.tns.present = count != 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compress_coeffs_shifts_only_without_middle_values() {
        let mut a = [0, 3, 12, 15];
        assert!(compress_coeffs(&mut a));
        assert_eq!(a, [0, 3, 4, 7]);
        let mut b = [0, 5];
        assert!(!compress_coeffs(&mut b));
    }

    #[test]
    fn ref_coefs_of_silence_have_no_gain() {
        let mut buf = vec![0.0_f64; 300];
        let mut refl: Arr<f64, MAX_LPC_ORDER> = Arr::new(0.0);
        let samples = [0.0_f32; 64];
        // the autocorrelation sums all start at 1.0, so the prediction error is zero and the gain undefined
        assert!(calc_ref_coefs_f(&mut buf, &samples, 12, &mut refl).is_nan());
    }
}
