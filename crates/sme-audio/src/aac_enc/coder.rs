// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2008-2009 Konstantin Shishkov
// Copyright (c) 2015 Rostislav Pehlivanov ( atomnuker gmail com )
// Copyright (c) Stratos Contributors. Modified: ported to Rust (C path only), 2026-11-06.
// Derived from: ffmpeg/libavcodec/aaccoder.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aaccoder_twoloop.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aaccoder_trellis.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aacenctab.h @ 1041abdc962f
//! The coefficient coder of FFmpeg's default `twoloop` coder: the scalefactor search
//! (`search_for_quantizers_twoloop`), the codebook trellis (`codebook_trellis_rate`), perceptual noise substitution
//! (`mark_pns`, `search_for_pns`), the mid/side decision (`search_for_ms`) and the special-band scalefactors.
//!
//! The two-loop search keeps two indexing slips of the C code because they shape the output: the form factor uses
//! `nzs[g]` and `swb_sizes[w]` where `nzs[w*16+g]` and `swb_sizes[g]` were meant.

use super::arr::Arr;
use super::psy::{PsyBand, aac_cutoff_from_bitrate};
use super::quant::QuantState;
use super::quant::{
    BandCost, abs_pow34, band_cost, bval2bmax, coef2minsf, find_form_factor, find_max_val, find_min_book,
    init_nextband_map, lcg_random, quantize_band_cost, quantize_band_cost_cached, sfdelta_can_remove_band,
    sfdelta_can_replace,
};
use super::tables::SCALEFACTOR_BITS;
use super::{
    Cpe, Ctx, INTENSITY_BT, INTENSITY_BT2, NOISE_BT, POW_SF2_ZERO, RESERVED_BT, SCALE_DIFF_ZERO, SCALE_DIV_512,
    SCALE_MAX_DIFF, SCALE_MAX_POS, SCALE_ONE_POS, Sce, Tables, c_d2i, c_f2i, ffmax, ffmin,
};

/// `NOISE_SPREAD_THRESHOLD`.
const NOISE_SPREAD_THRESHOLD: f32 = 0.9;
/// `NOISE_LAMBDA_REPLACE`.
const NOISE_LAMBDA_REPLACE: f32 = 1.948;
/// `NOISE_LOW_LIMIT` (Hz).
const NOISE_LOW_LIMIT: i32 = 4000;
/// `CB_TOT_ALL`.
const CB_TOT_ALL: usize = 15;
/// `aac_cb_out_map`.
const CB_OUT_MAP: [i32; CB_TOT_ALL] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 14, 15];
/// `aac_cb_in_map`.
const CB_IN_MAP: [usize; CB_TOT_ALL + 1] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0, 12, 13, 14];
/// `run_value_bits_long`.
const RUN_VALUE_BITS_LONG: [u8; 64] = [
    5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 10, 10, 10, 10, 10,
    10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 15,
];
/// `run_value_bits_short`.
const RUN_VALUE_BITS_SHORT: [u8; 16] = [3, 3, 3, 3, 3, 3, 3, 6, 6, 6, 6, 6, 6, 6, 6, 9];

/// `aac_cb_out_map[cb]`.
fn cb_out(cb: usize) -> i32 {
    CB_OUT_MAP.get(cb).copied().unwrap_or(0)
}

fn av_clipf(a: f32, amin: f32, amax: f32) -> f32 {
    ffmin(ffmax(a, amin), amax)
}

fn psy_band(ctx: &Ctx, channel: usize, idx: usize) -> PsyBand {
    ctx.psy
        .ch
        .get(channel)
        .and_then(|c| c.psy_bands.as_slice().get(idx))
        .copied()
        .unwrap_or_default()
}

/// The low-pass of the coder for a window length (`bandwidth * 2 * wlen / sample_rate`), as twoloop, `mark_pns`
/// and `search_for_pns` compute it; also returns the bandwidth.
fn coder_cutoff(ctx: &Ctx, wlen: i32) -> (i32, i32) {
    let channels = i64::try_from(ctx.channels).unwrap_or(1).max(1);
    let frame_bit_rate = (ctx.bit_rate / channels) as i32;
    // pns and intensity stereo are on: `frame_bit_rate *= 1.15f`
    let frame_bit_rate = c_f2i(frame_bit_rate as f32 * 1.15);
    let sr = i64::from(ctx.sample_rate);
    let bandwidth = (aac_cutoff_from_bitrate(i64::from(frame_bit_rate), 1, sr) as i32).max(3000);
    (bandwidth * 2 * wlen / ctx.sample_rate as i32, bandwidth)
}

/// `quantize_and_encode_band`: writes one band with the encoder's lambda.
pub(crate) fn quantize_and_encode_band(ctx: &mut Ctx, input: &[f32], size: usize, sf: i32, cb: i32, rtz: bool) {
    let p = BandCost {
        input,
        scaled: None,
        size,
        scale_idx: sf,
        cb,
        lambda: ctx.lambda,
        uplim: f32::INFINITY,
    };
    band_cost(&mut ctx.q, &ctx.tables, &p, Some(&mut ctx.pb), None, rtz);
}

/// `quantize_band_cost_bits` with `lambda = 0`.
fn band_bits(q: &mut QuantState, tables: &Tables, input: &[f32], scaled: &[f32], size: usize, sf: i32, cb: i32) -> i32 {
    let p = BandCost {
        input,
        scaled: Some(scaled),
        size,
        scale_idx: sf,
        cb,
        lambda: 0.0,
        uplim: f32::INFINITY,
    };
    quantize_band_cost(q, tables, &p).1.bits
}

#[derive(Clone, Copy, Default)]
struct Path {
    prev_idx: i32,
    cost: f32,
    run: usize,
}

/// `codebook_trellis_rate`: picks the codebook runs of window group `win` and writes the section data.
pub(crate) fn codebook_trellis_rate(ctx: &mut Ctx, sce: &mut Sce, win: usize, group_len: usize) {
    let max_sfb = sce.ics.max_sfb.min(119);
    let short = sce.ics.num_windows == 8;
    let run_bits: u32 = if short { 3 } else { 5 };
    let run_esc = (1_usize << run_bits) - 1;
    let rvb = |r: usize| -> u8 {
        if short {
            RUN_VALUE_BITS_SHORT.get(r).copied().unwrap_or(0)
        } else {
            RUN_VALUE_BITS_LONG.get(r).copied().unwrap_or(0)
        }
    };
    let mut path: Arr<Arr<Path, CB_TOT_ALL>, 121> = Arr::new(Arr::new(Path::default()));
    let mut next_minbits = f32::INFINITY;
    let mut next_mincb = 0_usize;
    {
        let Ctx { scoefs, .. } = ctx;
        abs_pow34(scoefs, sce.coeffs.as_slice());
    }
    let mut start = win * 128;
    for cb in 0..CB_TOT_ALL {
        path[0][cb] = Path {
            prev_idx: -1,
            cost: (run_bits + 4) as f32,
            run: 0,
        };
    }
    for swb in 0..max_sfb {
        let size = sce.ics.swb_size(swb);
        let b = (win * 16 + swb) & 127;
        if sce.zeroes[b] != 0 {
            let mut cost_stay_here = path[swb][0].cost;
            let cost_get_here = next_minbits + run_bits as f32 + 4.0;
            if rvb(path[swb][0].run) != rvb(path[swb][0].run + 1) {
                cost_stay_here += run_bits as f32;
            }
            if cost_get_here < cost_stay_here {
                path[swb + 1][0] = Path {
                    prev_idx: next_mincb as i32,
                    cost: cost_get_here,
                    run: 1,
                };
            } else {
                path[swb + 1][0] = Path {
                    prev_idx: 0,
                    cost: cost_stay_here,
                    run: path[swb][0].run + 1,
                };
            }
            next_minbits = path[swb + 1][0].cost;
            next_mincb = 0;
            for cb in 1..CB_TOT_ALL {
                path[swb + 1][cb] = Path {
                    prev_idx: -1,
                    cost: 61450.0,
                    run: 0,
                };
            }
        } else {
            let minbits = next_minbits;
            let mincb = next_mincb;
            let bt = sce.band_type[b];
            let startcb = usize::try_from(bt)
                .ok()
                .and_then(|i| CB_IN_MAP.get(i))
                .copied()
                .unwrap_or(0);
            next_minbits = f32::INFINITY;
            next_mincb = 0;
            for cb in 0..startcb.min(CB_TOT_ALL) {
                path[swb + 1][cb] = Path {
                    prev_idx: -1,
                    cost: 61450.0,
                    run: 0,
                };
            }
            for cb in startcb..CB_TOT_ALL {
                if cb >= 12 && bt != cb_out(cb) {
                    path[swb + 1][cb] = Path {
                        prev_idx: -1,
                        cost: 61450.0,
                        run: 0,
                    };
                    continue;
                }
                let mut bits = 0.0_f32;
                for w in 0..group_len {
                    let off = start + w * 128;
                    let input = sce.coeffs.as_slice().get(off..).unwrap_or(&[]);
                    let Ctx { q, tables, scoefs, .. } = &mut *ctx;
                    let scaled = scoefs.get(off..).unwrap_or(&[]);
                    bits += band_bits(q, tables, input, scaled, size, sce.sf_idx[b], cb_out(cb)) as f32;
                }
                let mut cost_stay_here = path[swb][cb].cost + bits;
                let cost_get_here = minbits + bits + run_bits as f32 + 4.0;
                if rvb(path[swb][cb].run) != rvb(path[swb][cb].run + 1) {
                    cost_stay_here += run_bits as f32;
                }
                if cost_get_here < cost_stay_here {
                    path[swb + 1][cb] = Path {
                        prev_idx: mincb as i32,
                        cost: cost_get_here,
                        run: 1,
                    };
                } else {
                    path[swb + 1][cb] = Path {
                        prev_idx: cb as i32,
                        cost: cost_stay_here,
                        run: path[swb][cb].run + 1,
                    };
                }
                if path[swb + 1][cb].cost < next_minbits {
                    next_minbits = path[swb + 1][cb].cost;
                    next_mincb = cb;
                }
            }
        }
        start += size;
    }

    // convert the path from a backward-linked list
    let mut stackrun: Arr<usize, 120> = Arr::new(0);
    let mut stackcb: Arr<usize, 120> = Arr::new(0);
    let mut stack_len = 0;
    let mut idx = 0_usize;
    for cb in 1..CB_TOT_ALL {
        if path[max_sfb][cb].cost < path[max_sfb][idx].cost {
            idx = cb;
        }
    }
    let mut ppos = max_sfb;
    while ppos > 0 && stack_len < 120 {
        let cb = idx.min(CB_TOT_ALL - 1);
        let run = path[ppos][cb].run;
        if run == 0 || run > ppos {
            break;
        }
        stackrun[stack_len] = run;
        stackcb[stack_len] = cb;
        idx = usize::try_from(path[ppos - run + 1][cb].prev_idx).unwrap_or(0);
        ppos -= run;
        stack_len += 1;
    }
    let mut start = 0;
    for i in (0..stack_len).rev() {
        let cb = cb_out(stackcb[i]);
        ctx.pb.put(4, cb as u32);
        let mut count = stackrun[i];
        for _ in 0..count {
            let b = (win * 16 + start) & 127;
            sce.zeroes[b] = u8::from(cb == 0);
            sce.band_type[b] = cb;
            start += 1;
        }
        while count >= run_esc {
            ctx.pb.put(run_bits, run_esc as u32);
            count -= run_esc;
        }
        ctx.pb.put(run_bits, count as u32);
    }
}

/// `set_special_band_scalefactors`.
pub(crate) fn set_special_band_scalefactors(sce: &mut Sce) {
    let mut prevscaler_n = -255;
    let mut prevscaler_i = 0;
    let mut bands = 0;
    let mut w = 0;
    while w < sce.ics.num_windows {
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            if sce.zeroes[b] != 0 {
                continue;
            }
            if sce.band_type[b] == INTENSITY_BT || sce.band_type[b] == INTENSITY_BT2 {
                sce.sf_idx[b] = c_f2i((sce.is_ener[b].log2() * 2.0).round()).clamp(-155, 100);
                bands += 1;
            } else if sce.band_type[b] == NOISE_BT {
                sce.sf_idx[b] = c_f2i(3.0 + (sce.pns_ener[b].log2() * 2.0).ceil()).clamp(-100, 155);
                if prevscaler_n == -255 {
                    prevscaler_n = sce.sf_idx[b];
                }
                bands += 1;
            }
        }
        w += sce.ics.group_len(w);
    }
    if bands == 0 {
        return;
    }
    let mut w = 0;
    while w < sce.ics.num_windows {
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            if sce.zeroes[b] != 0 {
                continue;
            }
            if sce.band_type[b] == INTENSITY_BT || sce.band_type[b] == INTENSITY_BT2 {
                prevscaler_i = av_clip(
                    sce.sf_idx[b],
                    prevscaler_i - SCALE_MAX_DIFF,
                    prevscaler_i + SCALE_MAX_DIFF,
                );
                sce.sf_idx[b] = prevscaler_i;
            } else if sce.band_type[b] == NOISE_BT {
                prevscaler_n = av_clip(
                    sce.sf_idx[b],
                    prevscaler_n - SCALE_MAX_DIFF,
                    prevscaler_n + SCALE_MAX_DIFF,
                );
                sce.sf_idx[b] = prevscaler_n;
            }
        }
        w += sce.ics.group_len(w);
    }
}

/// `av_clip` (`a < amin ? amin : a > amax ? amax : a`, no panic when `amin > amax`).
fn av_clip(a: i32, amin: i32, amax: i32) -> i32 {
    if a < amin {
        amin
    } else if a > amax {
        amax
    } else {
        a
    }
}

/// `ff_pns_bits`.
fn pns_bits(sce: &Sce, w: usize, g: usize) -> i32 {
    let prev = (w * 16 + g).wrapping_sub(1) & 127;
    if g == 0 || sce.zeroes[prev] == 0 || sce.can_pns[prev] == 0 {
        9
    } else {
        5
    }
}

/// Sum of the cached band costs over one window group (the repeated block of twoloop).
fn group_cost(ctx: &mut Ctx, sce: &Sce, w: usize, g: usize, start: usize, sf: i32, cb: i32) -> (f32, i32, f32) {
    let mut dist = 0.0_f32;
    let mut bits = 0_i32;
    let mut qenergy = 0.0_f32;
    let size = sce.ics.swb_size(g);
    for w2 in 0..sce.ics.group_len(w) {
        let off = start + w2 * 128;
        let input = sce.coeffs.as_slice().get(off..).unwrap_or(&[]);
        let Ctx { q, tables, scoefs, .. } = ctx;
        let scaled = scoefs.get(off..).unwrap_or(&[]);
        let p = BandCost {
            input,
            scaled: Some(scaled),
            size,
            scale_idx: sf,
            cb,
            lambda: 1.0,
            uplim: f32::INFINITY,
        };
        let (d, out) = quantize_band_cost_cached(q, tables, w + w2, g, &p, false);
        dist += d;
        bits += out.bits;
        qenergy += out.energy;
    }
    (dist, bits, qenergy)
}

/// One pass over all bands computing distortion and bits (the block twoloop runs in its inner loop and again to
/// recompute the distortion).
fn twoloop_pass(
    ctx: &mut Ctx,
    sce: &Sce,
    maxvals: &Arr<f32, 128>,
    dists: &mut Arr<f32, 128>,
    qenergies: &mut Arr<f32, 128>,
) -> i32 {
    let mut prev = -1;
    let mut tbits = 0;
    let mut w = 0;
    while w < sce.ics.num_windows {
        let mut start = w * 128;
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            if sce.zeroes[b] != 0 || sce.sf_idx[b] >= 218 {
                start += sce.ics.swb_size(g);
                if sce.can_pns[b] != 0 {
                    tbits += pns_bits(sce, w, g);
                }
                continue;
            }
            let cb = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b]);
            let (dist, mut bits, qenergy) = group_cost(ctx, sce, w, g, start, sce.sf_idx[b], cb);
            dists[b] = dist - bits as f32;
            qenergies[b] = qenergy;
            if prev != -1 {
                let sfdiff = av_clip(sce.sf_idx[b] - prev + SCALE_DIFF_ZERO, 0, 2 * SCALE_MAX_DIFF);
                bits += i32::from(SCALEFACTOR_BITS.get(sfdiff as usize).copied().unwrap_or(0));
            }
            tbits += bits;
            start += sce.ics.swb_size(g);
            prev = sce.sf_idx[b];
        }
        w += sce.ics.group_len(w);
    }
    tbits
}

/// `search_for_quantizers_twoloop` (ABR, no `-q:a`, no `-cutoff`).
pub(crate) fn search_for_quantizers_twoloop(ctx: &mut Ctx, sce: &mut Sce, lambda: f32) {
    let channels = ctx.channels.max(1);
    let mut destbits = c_d2i(
        ctx.bit_rate as f64 * 1024.0 / f64::from(ctx.sample_rate) / f64::from(channels as f32)
            * f64::from(lambda / 120.0),
    );
    let mut nzs: Arr<i32, 128> = Arr::new(0);
    let mut nextband: Arr<u8, 128> = Arr::new(0);
    let mut maxsf: Arr<i32, 128> = Arr::new(SCALE_MAX_POS);
    let mut minsf: Arr<i32, 128> = Arr::new(0);
    let mut dists: Arr<f32, 128> = Arr::new(0.0);
    let mut qenergies: Arr<f32, 128> = Arr::new(0.0);
    let mut uplims: Arr<f32, 128> = Arr::new(0.0);
    let mut euplims;
    let mut energies: Arr<f32, 128> = Arr::new(0.0);
    let mut maxvals: Arr<f32, 128> = Arr::new(0.0);
    let mut spread_thr_r: Arr<f32, 128> = Arr::new(0.0);
    let mut rdlambda = av_clipf(2.0 * 120.0 / lambda, 0.0625, 16.0);
    let nzslope = 1.5_f32;
    let rdmin = 0.031_25_f32;
    let rdmax = 1.0_f32;
    let maxits = 30;
    let mut its = 0;
    let mut allz = false;
    let zeroscale = if lambda > 120.0 {
        av_clipf((120.0_f32 / lambda).powf(0.25), 0.0625, 1.0)
    } else {
        1.0
    };
    if ctx.psy.bitres_alloc >= 0 {
        destbits = c_f2i(ctx.psy.bitres_alloc as f32 * (lambda / 120.0));
    }
    let mut toomanybits = destbits + destbits / 8;
    let mut toofewbits = destbits - destbits / 8;
    let sfoffs = 0.0_f32;
    rdlambda = rdlambda.sqrt();

    let wlen = 1024 / sce.ics.num_windows.max(1) as i32;
    let (cutoff, bandwidth) = coder_cutoff(ctx, wlen);
    ctx.psy.cutoff = bandwidth;
    let pns_start_pos = NOISE_LOW_LIMIT * 2 * wlen / ctx.sample_rate as i32;

    destbits = destbits.min(5800);
    toomanybits = toomanybits.min(5800);
    toofewbits = toofewbits.min(5800);

    let mut min_spread_thr_r = -1.0_f32;
    let mut max_spread_thr_r = -1.0_f32;
    let cur = ctx.cur_channel;
    let mut w = 0;
    while w < sce.ics.num_windows {
        let gl = sce.ics.group_len(w);
        let mut start = 0_i32;
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            let mut nz = 0;
            let mut uplim = 0.0_f32;
            let mut energy = 0.0_f32;
            let mut spread = 0.0_f32;
            for w2 in 0..gl {
                let band = psy_band(ctx, cur, (w + w2) * 16 + g);
                if start >= cutoff || band.energy <= band.threshold * zeroscale || band.threshold == 0.0 {
                    sce.zeroes[((w + w2) * 16 + g) & 127] = 1;
                    continue;
                }
                nz = 1;
            }
            if nz != 0 {
                nz = 0;
                for w2 in 0..gl {
                    let band = psy_band(ctx, cur, (w + w2) * 16 + g);
                    if band.energy <= band.threshold * zeroscale || band.threshold == 0.0 {
                        continue;
                    }
                    uplim += band.threshold;
                    energy += band.energy;
                    spread += band.spread;
                    nz += 1;
                }
            }
            uplims[b] = uplim;
            energies[b] = energy;
            nzs[b] = nz;
            sce.zeroes[b] = u8::from(nz == 0);
            allz |= nz != 0;
            if nz != 0 && sce.can_pns[b] != 0 {
                spread_thr_r[b] = energy * nz as f32 / (uplim * spread);
                if min_spread_thr_r < 0.0 {
                    min_spread_thr_r = spread_thr_r[b];
                    max_spread_thr_r = spread_thr_r[b];
                } else {
                    min_spread_thr_r = ffmin(min_spread_thr_r, spread_thr_r[b]);
                    max_spread_thr_r = ffmax(max_spread_thr_r, spread_thr_r[b]);
                }
            }
            start += sce.ics.swb_size(g) as i32;
        }
        w += gl;
    }

    // initial scalers
    let mut minscaler = 65535;
    let mut w = 0;
    while w < sce.ics.num_windows {
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            if sce.zeroes[b] != 0 {
                sce.sf_idx[b] = SCALE_ONE_POS;
                continue;
            }
            let v = f64::from(SCALE_ONE_POS)
                + 1.75 * f64::from((ffmax(0.00125, uplims[b]) / sce.ics.swb_size(g) as f32).log2())
                + f64::from(sfoffs);
            sce.sf_idx[b] = av_clip(c_d2i(v), 60, SCALE_MAX_POS);
            minscaler = minscaler.min(sce.sf_idx[b]);
        }
        w += sce.ics.group_len(w);
    }
    minscaler = av_clip(minscaler, SCALE_ONE_POS - SCALE_DIV_512, SCALE_MAX_POS - SCALE_DIV_512);
    let mut w = 0;
    while w < sce.ics.num_windows {
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            if sce.zeroes[b] == 0 {
                sce.sf_idx[b] = av_clip(sce.sf_idx[b], minscaler, minscaler + SCALE_MAX_DIFF - 1);
            }
        }
        w += sce.ics.group_len(w);
    }
    if !allz {
        return;
    }
    {
        let Ctx { scoefs, q, .. } = ctx;
        abs_pow34(scoefs, sce.coeffs.as_slice());
        q.cache_init();
    }
    let mut w = 0;
    while w < sce.ics.num_windows {
        let gl = sce.ics.group_len(w);
        let mut start = w * 128;
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            let size = sce.ics.swb_size(g);
            maxvals[b] = find_max_val(gl, size, ctx.scoefs.get(start..).unwrap_or(&[]));
            if maxvals[b] > 0.0 {
                let minsfidx = i32::from(coef2minsf(maxvals[b]));
                for w2 in 0..gl {
                    minsf[((w + w2) * 16 + g) & 127] = minsfidx;
                }
            }
            start += size;
        }
        w += gl;
    }

    // scale uplims by the band's form factor
    euplims = uplims;
    let mut w = 0;
    while w < sce.ics.num_windows {
        let gl = sce.ics.group_len(w);
        let de_psy_factor = if sce.ics.num_windows > 1 { 8.0 / gl as f32 } else { 1.0 };
        let mut start = w * 128;
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            // FFmpeg indexes `nzs[g]` and `swb_sizes[w]` here, kept for identical output.
            let nzg = nzs[g & 127];
            if nzg > 0 {
                let size = sce.ics.swb_size(g);
                let sizew = sce.ics.swb_size(w) as i32;
                let coefs = sce.coeffs.as_slice().get(start..).unwrap_or(&[]);
                let cleanup_factor = {
                    let c = av_clipf(start as f32 / (cutoff as f32 * 0.75), 1.0, 2.0);
                    c * c
                };
                let mut energy2uplim = find_form_factor(
                    gl,
                    size,
                    uplims[b] / (nzg * sizew) as f32,
                    coefs,
                    nzslope * cleanup_factor,
                );
                energy2uplim *= de_psy_factor;
                energy2uplim = energy2uplim.sqrt();
                energy2uplim = ffmax(0.015_625, ffmin(1.0, energy2uplim));
                uplims[b] *= av_clipf(rdlambda * energy2uplim, rdmin, rdmax) * gl as f32;

                let mut energy2uplim = find_form_factor(gl, size, uplims[b] / (nzg * sizew) as f32, coefs, 2.0);
                energy2uplim *= de_psy_factor;
                energy2uplim = energy2uplim.sqrt();
                energy2uplim = ffmax(0.015_625, ffmin(1.0, energy2uplim));
                euplims[b] *= av_clipf(rdlambda * energy2uplim * gl as f32, 0.5, 1.0);
            }
            start += sce.ics.swb_size(g);
        }
        w += gl;
    }

    // two-loop search
    let mut fflag;
    loop {
        let mut qstep = if its != 0 { 1 } else { 32 };
        let mut tbits;
        let mut recomprd;
        loop {
            let mut changed = false;
            recomprd = false;
            tbits = twoloop_pass(ctx, sce, &maxvals, &mut dists, &mut qenergies);
            if tbits > toomanybits {
                recomprd = true;
                for i in 0..128 {
                    if sce.sf_idx[i] < SCALE_MAX_POS - SCALE_DIV_512 {
                        let maxsf_i = if tbits > 5800 { SCALE_MAX_POS } else { maxsf[i] };
                        let new_sf = maxsf_i.min(sce.sf_idx[i] + qstep);
                        if new_sf != sce.sf_idx[i] {
                            sce.sf_idx[i] = new_sf;
                            changed = true;
                        }
                    }
                }
            } else if tbits < toofewbits {
                recomprd = true;
                for i in 0..128 {
                    if sce.sf_idx[i] > SCALE_ONE_POS {
                        let new_sf = minsf[i].max(SCALE_ONE_POS).max(sce.sf_idx[i] - qstep);
                        if new_sf != sce.sf_idx[i] {
                            sce.sf_idx[i] = new_sf;
                            changed = true;
                        }
                    }
                }
            }
            qstep >>= 1;
            if qstep == 0 && tbits > toomanybits && sce.sf_idx[0] < 217 && changed {
                qstep = 1;
            }
            if qstep == 0 {
                break;
            }
        }

        let mut overdist = true;
        fflag = tbits < toofewbits;
        let mut i = 0;
        while i < 2 && (overdist || recomprd) {
            if recomprd {
                tbits = twoloop_pass(ctx, sce, &maxvals, &mut dists, &mut qenergies);
            }
            if i == 0 && its > maxits / 2 && tbits > toofewbits {
                let mut maxoverdist = 0.0_f32;
                let ovrfactor = 1.0 + (maxits - its) as f32 * 16.0 / maxits as f32;
                let mut nover = 0;
                recomprd = false;
                let mut w = 0;
                while w < sce.ics.num_windows {
                    for g in 0..sce.ics.num_swb {
                        let b = (w * 16 + g) & 127;
                        if sce.zeroes[b] == 0 && sce.sf_idx[b] > SCALE_ONE_POS && dists[b] > uplims[b] * ovrfactor {
                            let ovrdist = dists[b] / ffmax(uplims[b], euplims[b]);
                            maxoverdist = ffmax(maxoverdist, ovrdist);
                            nover += 1;
                        }
                    }
                    w += sce.ics.group_len(w);
                }
                overdist = nover != 0;
                if overdist {
                    let mut minspread = max_spread_thr_r;
                    let mut maxspread = min_spread_thr_r;
                    let mut zeroable = 0_i32;
                    let mut zeroed = 0_i32;
                    let mut w = 0;
                    while w < sce.ics.num_windows {
                        let mut start = 0_i32;
                        for g in 0..sce.ics.num_swb {
                            let b = (w * 16 + g) & 127;
                            if start >= pns_start_pos && sce.zeroes[b] == 0 && sce.can_pns[b] != 0 {
                                minspread = ffmin(minspread, spread_thr_r[b]);
                                maxspread = ffmax(maxspread, spread_thr_r[b]);
                                zeroable += 1;
                            }
                            start += sce.ics.swb_size(g) as i32;
                        }
                        w += sce.ics.group_len(w);
                    }
                    let mut zspread = (maxspread - minspread) * 0.0125 + minspread;
                    let third = ((toomanybits - tbits) as f32 * min_spread_thr_r
                        + (tbits - toofewbits) as f32 * max_spread_thr_r)
                        / (toomanybits - toofewbits + 1) as f32;
                    zspread = ffmin(ffmin(min_spread_thr_r * 8.0, zspread), third);
                    let maxzeroed = zeroable.min(1.max((zeroable * its + maxits - 1) / (2 * maxits)));
                    for zloop in 0..2 {
                        let loopovrfactor = if zloop != 0 { 1.0 } else { ovrfactor };
                        let loopminsf = if zloop != 0 {
                            SCALE_ONE_POS - SCALE_DIV_512
                        } else {
                            SCALE_ONE_POS
                        };
                        let mut g = sce.ics.num_swb.saturating_sub(1);
                        while g > 0 && zeroed < maxzeroed {
                            if (sce.ics.swb_off(g) as i32) >= pns_start_pos {
                                let mut w = 0;
                                while w < sce.ics.num_windows {
                                    let b = (w * 16 + g) & 127;
                                    if sce.zeroes[b] == 0
                                        && sce.can_pns[b] != 0
                                        && spread_thr_r[b] <= zspread
                                        && sce.sf_idx[b] > loopminsf
                                    {
                                        let take = dists[b] > loopovrfactor * uplims[b] || {
                                            let mcb = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b]);
                                            mcb == 0 || (mcb <= 1 && dists[b] > ffmin(uplims[b], euplims[b]))
                                        };
                                        if take {
                                            sce.zeroes[b] = 1;
                                            sce.band_type[b] = 0;
                                            zeroed += 1;
                                        }
                                    }
                                    w += sce.ics.group_len(w);
                                }
                            }
                            g -= 1;
                        }
                    }
                    if zeroed != 0 {
                        recomprd = true;
                        fflag = true;
                    }
                }
            }
            i += 1;
        }

        let mut minscaler = SCALE_MAX_POS;
        let mut w = 0;
        while w < sce.ics.num_windows {
            for g in 0..sce.ics.num_swb {
                let b = (w * 16 + g) & 127;
                if sce.zeroes[b] == 0 {
                    minscaler = minscaler.min(sce.sf_idx[b]);
                }
            }
            w += sce.ics.group_len(w);
        }
        minscaler = av_clip(minscaler, SCALE_ONE_POS - SCALE_DIV_512, SCALE_MAX_POS - SCALE_DIV_512);
        let mut nminscaler = minscaler;
        let mut prev = -1;
        let mut w = 0;
        while w < sce.ics.num_windows {
            let gl = sce.ics.group_len(w);
            let depth = if its > maxits / 2 {
                if its > maxits * 2 / 3 { 1 } else { 3 }
            } else {
                10
            };
            let edepth = depth + 2;
            let mut uplmax = its as f32 / (maxits as f32 * 0.25) + 1.0;
            uplmax *= if tbits > destbits {
                ffmin(2.0, tbits as f32 / destbits.max(1) as f32)
            } else {
                1.0
            };
            let mut start = w * 128;
            for g in 0..sce.ics.num_swb {
                let b = (w * 16 + g) & 127;
                let prevsc = sce.sf_idx[b];
                if prev < 0 && sce.zeroes[b] == 0 {
                    prev = sce.sf_idx[0];
                }
                if sce.zeroes[b] == 0 {
                    let cmb = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b]);
                    let mindeltasf = 0.max(prev - SCALE_MAX_DIFF);
                    let maxdeltasf = (SCALE_MAX_POS - SCALE_DIV_512).min(prev + SCALE_MAX_DIFF);
                    if (cmb == 0 || dists[b] > uplims[b]) && sce.sf_idx[b] > mindeltasf.max(minsf[b]) {
                        let mut i = 0;
                        while i < edepth && sce.sf_idx[b] > mindeltasf {
                            let mb = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b] - 1);
                            let cb = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b]);
                            if cb == 0 {
                                maxsf[b] = (sce.sf_idx[b] - 1).min(maxsf[b]);
                            } else if i >= depth && dists[b] < euplims[b] {
                                break;
                            }
                            if g == 0 && sce.ics.num_windows > 1 && dists[b] >= euplims[b] {
                                maxsf[b] = sce.sf_idx[b].min(maxsf[b]);
                            }
                            let (dist, bits, qenergy) = group_cost(ctx, sce, w, g, start, sce.sf_idx[b] - 1, cb);
                            sce.sf_idx[b] -= 1;
                            dists[b] = dist - bits as f32;
                            qenergies[b] = qenergy;
                            if mb != 0
                                && (sce.sf_idx[b] < mindeltasf
                                    || (dists[b] < ffmin(uplmax * uplims[b], euplims[b])
                                        && (qenergies[b] - energies[b]).abs() < euplims[b]))
                            {
                                break;
                            }
                            i += 1;
                        }
                    } else if tbits > toofewbits
                        && sce.sf_idx[b] < maxdeltasf.min(maxsf[b])
                        && dists[b] < ffmin(euplims[b], uplims[b])
                        && (qenergies[b] - energies[b]).abs() < euplims[b]
                    {
                        let mut i = 0;
                        while i < depth && sce.sf_idx[b] < maxdeltasf {
                            let cb = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b] + 1);
                            if cb > 0 {
                                let (mut dist, bits, qenergy) =
                                    group_cost(ctx, sce, w, g, start, sce.sf_idx[b] + 1, cb);
                                dist -= bits as f32;
                                if dist < ffmin(euplims[b], uplims[b]) {
                                    sce.sf_idx[b] += 1;
                                    dists[b] = dist;
                                    qenergies[b] = qenergy;
                                } else {
                                    break;
                                }
                            } else {
                                maxsf[b] = sce.sf_idx[b].min(maxsf[b]);
                                break;
                            }
                            i += 1;
                        }
                    }
                    sce.sf_idx[b] = av_clip(sce.sf_idx[b], mindeltasf, maxdeltasf);
                    prev = sce.sf_idx[b];
                    if sce.sf_idx[b] != prevsc {
                        fflag = true;
                    }
                    nminscaler = nminscaler.min(sce.sf_idx[b]);
                    sce.band_type[b] = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b]);
                }
                start += sce.ics.swb_size(g);
            }
            w += gl;
        }

        // re-clamp the scalefactor differences
        let mut prev = -1;
        let mut w = 0;
        while w < sce.ics.num_windows {
            for g in 0..sce.ics.num_swb {
                let b = (w * 16 + g) & 127;
                if sce.zeroes[b] == 0 {
                    let prevsf = sce.sf_idx[b];
                    if prev < 0 {
                        prev = prevsf;
                    }
                    sce.sf_idx[b] = av_clip(sce.sf_idx[b], prev - SCALE_MAX_DIFF, prev + SCALE_MAX_DIFF);
                    sce.band_type[b] = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b]);
                    prev = sce.sf_idx[b];
                    if !fflag && prevsf != sce.sf_idx[b] {
                        fflag = true;
                    }
                }
            }
            w += sce.ics.group_len(w);
        }
        its += 1;
        if !(fflag && its < maxits) {
            break;
        }
    }

    init_nextband_map(sce, &mut nextband);
    let mut prev = -1;
    let mut w = 0;
    while w < sce.ics.num_windows {
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            if sce.zeroes[b] == 0 {
                sce.band_type[b] = find_min_book(&ctx.tables, maxvals[b], sce.sf_idx[b]);
                if sce.band_type[b] <= 0 {
                    if !sfdelta_can_remove_band(sce, &nextband, prev, b) {
                        sce.band_type[b] = 1;
                    } else {
                        sce.zeroes[b] = 1;
                        sce.band_type[b] = 0;
                    }
                }
            } else {
                sce.band_type[b] = 0;
            }
            if sce.zeroes[b] == 0 {
                if prev == -1 && sce.zeroes[0] != 0 {
                    sce.sf_idx[0] = sce.sf_idx[b];
                }
                prev = sce.sf_idx[b];
            }
        }
        w += sce.ics.group_len(w);
    }
}

/// Inputs `mark_pns` and `search_for_pns` share.
struct PnsParams {
    cutoff: i32,
    freq_mult: f32,
    spread_threshold: f32,
    pns_transient_energy_r: f32,
}

fn pns_params(ctx: &Ctx, sce: &Sce) -> PnsParams {
    let wlen = 1024 / sce.ics.num_windows.max(1) as i32;
    let lambda = ctx.lambda;
    PnsParams {
        cutoff: coder_cutoff(ctx, wlen).0,
        freq_mult: ctx.sample_rate as f32 * 0.5 / wlen as f32,
        spread_threshold: ffmin(0.75, NOISE_SPREAD_THRESHOLD * ffmax(0.5, lambda / 100.0)),
        pns_transient_energy_r: ffmin(0.7, lambda / 140.0),
    }
}

/// Energy, threshold, spread and the energy range over a window group (shared by both PNS passes).
fn group_bands(ctx: &Ctx, w: usize, g: usize, gl: usize) -> (f32, f32, f32, f32, f32) {
    let mut sfb_energy = 0.0_f32;
    let mut threshold = 0.0_f32;
    let mut spread = 2.0_f32;
    let mut min_energy = -1.0_f32;
    let mut max_energy = 0.0_f32;
    for w2 in 0..gl {
        let band = psy_band(ctx, ctx.cur_channel, (w + w2) * 16 + g);
        sfb_energy += band.energy;
        spread = ffmin(spread, band.spread);
        threshold += band.threshold;
        if w2 == 0 {
            min_energy = band.energy;
            max_energy = band.energy;
        } else {
            min_energy = ffmin(min_energy, band.energy);
            max_energy = ffmax(max_energy, band.energy);
        }
    }
    (sfb_energy, threshold, spread, min_energy, max_energy)
}

/// `mark_pns`.
pub(crate) fn mark_pns(ctx: &mut Ctx, sce: &mut Sce) {
    let p = pns_params(ctx, sce);
    sce.band_alt = sce.band_type;
    let mut w = 0;
    while w < sce.ics.num_windows {
        let gl = sce.ics.group_len(w);
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            let start = sce.ics.swb_off(g) as i32;
            let freq = start as f32 * p.freq_mult;
            let freq_boost = ffmax(0.88 * freq / NOISE_LOW_LIMIT as f32, 1.0);
            if freq < NOISE_LOW_LIMIT as f32 || start >= p.cutoff {
                sce.can_pns[b] = 0;
                continue;
            }
            let (sfb_energy, threshold, spread, min_energy, max_energy) = group_bands(ctx, w, g, gl);
            sce.pns_ener[b] = sfb_energy;
            sce.can_pns[b] = u8::from(
                !(sfb_energy < threshold * (1.5 / freq_boost).sqrt()
                    || spread < p.spread_threshold
                    || min_energy < p.pns_transient_energy_r * max_energy),
            );
        }
        w += gl;
    }
}

/// `search_for_pns`.
pub(crate) fn search_for_pns(ctx: &mut Ctx, sce: &mut Sce) {
    let p = pns_params(ctx, sce);
    let lambda = ctx.lambda;
    let thr_mult = NOISE_LAMBDA_REPLACE * (100.0 / lambda);
    let dist_bias = av_clipf(4.0 * 120.0 / lambda, 0.25, 4.0);
    let mut prev = -1000;
    let mut prev_sf = -1;
    let mut nextband: Arr<u8, 128> = Arr::new(0);
    let mut pns: Arr<f32, 128> = Arr::new(0.0);
    let mut pns34: Arr<f32, 128> = Arr::new(0.0);
    let mut nor34: Arr<f32, 128> = Arr::new(0.0);
    sce.band_alt = sce.band_type;
    init_nextband_map(sce, &mut nextband);
    let mut w = 0;
    while w < sce.ics.num_windows {
        let gl = sce.ics.group_len(w);
        for g in 0..sce.ics.num_swb {
            let b = (w * 16 + g) & 127;
            let off = sce.ics.swb_off(g) as i32;
            let freq = off as f32 * p.freq_mult;
            let freq_boost = ffmax(0.88 * freq / NOISE_LOW_LIMIT as f32, 1.0);
            if freq < NOISE_LOW_LIMIT as f32 || off >= p.cutoff {
                if sce.zeroes[b] == 0 {
                    prev_sf = sce.sf_idx[b];
                }
                continue;
            }
            let (sfb_energy, threshold, spread, min_energy, max_energy) = group_bands(ctx, w, g, gl);
            let dist_thresh = av_clipf(2.5 * NOISE_LOW_LIMIT as f32 / freq, 0.5, 2.5) * dist_bias;
            if (sce.zeroes[b] == 0 && !sfdelta_can_remove_band(sce, &nextband, prev_sf, b))
                || ((sce.zeroes[b] != 0 || sce.band_alt[b] == 0) && sfb_energy < threshold * (1.0 / freq_boost).sqrt())
                || spread < p.spread_threshold
                || (sce.zeroes[b] == 0 && sce.band_alt[b] != 0 && sfb_energy > threshold * thr_mult * freq_boost)
                || min_energy < p.pns_transient_energy_r * max_energy
            {
                sce.pns_ener[b] = sfb_energy;
                if sce.zeroes[b] == 0 {
                    prev_sf = sce.sf_idx[b];
                }
                continue;
            }
            let pns_tgt_energy = sfb_energy * ffmin(1.0, spread * spread);
            let noise_sfi = c_f2i((pns_tgt_energy.log2() * 2.0).round()).clamp(-100, 155);
            let noise_amp = -ctx.tables.pow2sf(noise_sfi + POW_SF2_ZERO);
            if prev != -1000 {
                let noise_sfdiff = noise_sfi - prev + SCALE_DIFF_ZERO;
                if !(0..=2 * SCALE_MAX_DIFF).contains(&noise_sfdiff) {
                    if sce.zeroes[b] == 0 {
                        prev_sf = sce.sf_idx[b];
                    }
                    continue;
                }
            }
            let size = sce.ics.swb_size(g).min(128);
            let mut dist1 = 0.0_f32;
            let mut dist2 = 0.0_f32;
            let mut pns_energy = 0.0_f32;
            for w2 in 0..gl {
                let start_c = (w + w2) * 128 + sce.ics.swb_off(g);
                let wb = ((w + w2) * 16 + g) & 127;
                let band = psy_band(ctx, ctx.cur_channel, (w + w2) * 16 + g);
                for v in pns.iter_mut().take(size) {
                    ctx.random_state = lcg_random(ctx.random_state);
                    *v = ctx.random_state as f32;
                }
                let mut band_energy = 0.0_f32;
                for &v in pns.iter().take(size) {
                    band_energy += v * v;
                }
                let scale = noise_amp / band_energy.sqrt();
                for v in pns.iter_mut().take(size) {
                    *v *= scale;
                }
                let mut pns_senergy = 0.0_f32;
                for &v in pns.iter().take(size) {
                    pns_senergy += v * v;
                }
                pns_energy += pns_senergy;
                let coefs = sce.coeffs.as_slice().get(start_c..).unwrap_or(&[]);
                abs_pow34(&mut nor34[..size], coefs);
                abs_pow34(&mut pns34[..size], &pns[..size]);
                let cost = BandCost {
                    input: coefs,
                    scaled: Some(&nor34[..size]),
                    size,
                    scale_idx: sce.sf_idx[wb],
                    cb: sce.band_alt[wb],
                    lambda: lambda / band.threshold,
                    uplim: f32::INFINITY,
                };
                dist1 += quantize_band_cost(&mut ctx.q, &ctx.tables, &cost).0;
                dist2 += band.energy / (band.spread * band.spread) * lambda * dist_thresh / band.threshold;
            }
            if g != 0 && sce.band_type[(b + 127) & 127] == NOISE_BT {
                dist2 += 5.0;
            } else {
                dist2 += 9.0;
            }
            let energy_ratio = pns_tgt_energy / pns_energy;
            sce.pns_ener[b] = energy_ratio * pns_tgt_energy;
            if sce.zeroes[b] != 0
                || sce.band_alt[b] == 0
                || (energy_ratio > 0.85 && energy_ratio < 1.25 && dist2 < dist1)
            {
                sce.band_type[b] = NOISE_BT;
                sce.zeroes[b] = 0;
                prev = noise_sfi;
            } else if sce.zeroes[b] == 0 {
                prev_sf = sce.sf_idx[b];
            }
        }
        w += gl;
    }
}

/// `search_for_ms`.
pub(crate) fn search_for_ms(ctx: &mut Ctx, cpe: &mut Cpe) {
    if !cpe.common_window {
        return;
    }
    let lambda = ctx.lambda;
    let mslambda = ffmin(1.0, lambda / 120.0);
    let mut nextband0: Arr<u8, 128> = Arr::new(0);
    let mut nextband1: Arr<u8, 128> = Arr::new(0);
    let mut m: Arr<f32, 128> = Arr::new(0.0);
    let mut s: Arr<f32, 128> = Arr::new(0.0);
    let mut l34: Arr<f32, 128> = Arr::new(0.0);
    let mut r34: Arr<f32, 128> = Arr::new(0.0);
    let mut m34: Arr<f32, 128> = Arr::new(0.0);
    let mut s34: Arr<f32, 128> = Arr::new(0.0);
    let cur = ctx.cur_channel;
    let [sce0, sce1] = &mut cpe.ch;
    init_nextband_map(sce0, &mut nextband0);
    init_nextband_map(sce1, &mut nextband1);
    let mut prev_mid = sce0.sf_idx[0];
    let mut prev_side = sce1.sf_idx[0];
    let num_swb = sce0.ics.num_swb;
    let mut w = 0;
    while w < sce0.ics.num_windows {
        let gl = sce0.ics.group_len(w);
        let mut start = 0;
        for g in 0..num_swb {
            let b = (w * 16 + g) & 127;
            let size = sce0.ics.swb_size(g).min(128);
            let bmax = bval2bmax(g as f32 * 17.0 / num_swb as f32) / 0.0045;
            if cpe.is_mask[b] == 0 {
                cpe.ms_mask[b] = 0;
            }
            if sce0.zeroes[b] == 0 && sce1.zeroes[b] == 0 && cpe.is_mask[b] == 0 {
                let mut mmax = 0.0_f32;
                let mut smax = 0.0_f32;
                let fill_ms =
                    |m: &mut Arr<f32, 128>, s: &mut Arr<f32, 128>, sce0: &super::Sce, sce1: &super::Sce, w2: usize| {
                        for i in 0..size {
                            let k = start + (w + w2) * 128 + i;
                            let c0 = sce0.coeffs.as_slice().get(k).copied().unwrap_or(0.0);
                            let c1 = sce1.coeffs.as_slice().get(k).copied().unwrap_or(0.0);
                            m[i] = (f64::from(c0 + c1) * 0.5) as f32;
                            s[i] = m[i] - c1;
                        }
                    };
                for w2 in 0..gl {
                    fill_ms(&mut m, &mut s, sce0, sce1, w2);
                    abs_pow34(&mut m34[..size], &m[..size]);
                    abs_pow34(&mut s34[..size], &s[..size]);
                    for i in 0..size {
                        mmax = ffmax(mmax, m34[i]);
                        smax = ffmax(smax, s34[i]);
                    }
                }
                for sid_sf_boost in 0..4 {
                    let mut dist1 = 0.0_f32;
                    let mut dist2 = 0.0_f32;
                    let mut b0 = 0_i32;
                    let mut b1 = 0_i32;
                    let minidx = sce0.sf_idx[b].min(sce1.sf_idx[b]);
                    let mididx = av_clip(minidx, 0, SCALE_MAX_POS - SCALE_DIV_512);
                    let sididx = av_clip(minidx - sid_sf_boost * 3, 0, SCALE_MAX_POS - SCALE_DIV_512);
                    if sce0.band_type[b] != NOISE_BT
                        && sce1.band_type[b] != NOISE_BT
                        && (!sfdelta_can_replace(sce0, &nextband0, prev_mid, mididx, b)
                            || !sfdelta_can_replace(sce1, &nextband1, prev_side, sididx, b))
                    {
                        continue;
                    }
                    let midcb = find_min_book(&ctx.tables, mmax, mididx).max(1);
                    let sidcb = find_min_book(&ctx.tables, smax, sididx).max(1);
                    for w2 in 0..gl {
                        let band0 = psy_band(ctx, cur, (w + w2) * 16 + g);
                        let band1 = psy_band(ctx, cur + 1, (w + w2) * 16 + g);
                        let minthr = ffmin(band0.threshold, band1.threshold);
                        fill_ms(&mut m, &mut s, sce0, sce1, w2);
                        let k = start + (w + w2) * 128;
                        let c0 = sce0.coeffs.as_slice().get(k..).unwrap_or(&[]);
                        let c1 = sce1.coeffs.as_slice().get(k..).unwrap_or(&[]);
                        abs_pow34(&mut l34[..size], c0);
                        abs_pow34(&mut r34[..size], c1);
                        abs_pow34(&mut m34[..size], &m[..size]);
                        abs_pow34(&mut s34[..size], &s[..size]);
                        let fmin = f32::MIN_POSITIVE;
                        let (d1, o1) = quantize_band_cost(
                            &mut ctx.q,
                            &ctx.tables,
                            &BandCost::scaled(
                                c0,
                                &l34[..size],
                                size,
                                sce0.sf_idx[b],
                                sce0.band_type[b],
                                lambda / (band0.threshold + fmin),
                            ),
                        );
                        let (d2, o2) = quantize_band_cost(
                            &mut ctx.q,
                            &ctx.tables,
                            &BandCost::scaled(
                                c1,
                                &r34[..size],
                                size,
                                sce1.sf_idx[b],
                                sce1.band_type[b],
                                lambda / (band1.threshold + fmin),
                            ),
                        );
                        let (d3, o3) = quantize_band_cost(
                            &mut ctx.q,
                            &ctx.tables,
                            &BandCost::scaled(&m[..size], &m34[..size], size, mididx, midcb, lambda / (minthr + fmin)),
                        );
                        let (d4, o4) = quantize_band_cost(
                            &mut ctx.q,
                            &ctx.tables,
                            &BandCost::scaled(
                                &s[..size],
                                &s34[..size],
                                size,
                                sididx,
                                sidcb,
                                mslambda / (minthr * bmax + fmin),
                            ),
                        );
                        dist1 += d1;
                        dist1 += d2;
                        dist2 += d3;
                        dist2 += d4;
                        b0 += o1.bits + o2.bits;
                        b1 += o3.bits + o4.bits;
                        dist1 -= (o1.bits + o2.bits) as f32;
                        dist2 -= (o3.bits + o4.bits) as f32;
                    }
                    cpe.ms_mask[b] = u8::from(dist2 <= dist1 && b1 < b0);
                    if cpe.ms_mask[b] != 0 {
                        if sce0.band_type[b] != NOISE_BT && sce1.band_type[b] != NOISE_BT {
                            sce0.sf_idx[b] = mididx;
                            sce1.sf_idx[b] = sididx;
                            sce0.band_type[b] = midcb;
                            sce1.band_type[b] = sidcb;
                        } else if (sce0.band_type[b] != NOISE_BT) ^ (sce1.band_type[b] != NOISE_BT) {
                            cpe.ms_mask[b] = 0;
                        }
                        break;
                    } else if b1 > b0 {
                        break;
                    }
                }
            }
            if sce0.zeroes[b] == 0 && sce0.band_type[b] < RESERVED_BT {
                prev_mid = sce0.sf_idx[b];
            }
            if sce1.zeroes[b] == 0 && cpe.is_mask[b] == 0 && sce1.band_type[b] < RESERVED_BT {
                prev_side = sce1.sf_idx[b];
            }
            start += sce0.ics.swb_size(g);
        }
        w += gl;
    }
}
