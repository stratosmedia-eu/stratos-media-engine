// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2015 Rostislav Pehlivanov
// Copyright (c) Stratos Contributors. Modified: ported to Rust (C path only), 2026-11-06.
// Derived from: ffmpeg/libavcodec/aacenc_is.c @ 1041abdc962f
//! Intensity stereo search for the AAC encoder (`ff_aac_search_for_is`): for each band of a channel pair above
//! about 6.1 kHz it compares the cost of coding both channels with coding one scaled channel plus a position.

use super::arr::Arr;
use super::quant::{
    BandCost, abs_pow34, find_max_val, find_min_book, init_nextband_map, pos_pow34, quantize_band_cost,
    sfdelta_can_remove_band,
};
use super::{Cpe, Ctx, INTENSITY_BT, INTENSITY_BT2, NOISE_BT, RESERVED_BT, ffmin};

/// `INT_STEREO_LOW_LIMIT` (Hz).
const INT_STEREO_LOW_LIMIT: f32 = 6100.0;

/// `struct AACISError`.
#[derive(Default, Clone, Copy)]
struct IsError {
    pass: bool,
    phase: i32,
    error: f32,
    ener01: f32,
}

/// `aac_is_encoding_err`.
fn is_encoding_err(
    ctx: &mut Ctx,
    cpe: &Cpe,
    start: usize,
    w: usize,
    g: usize,
    ener: (f32, f32, f32),
    phase: i32,
) -> IsError {
    let (ener0, ener1, ener01) = ener;
    if ener01 <= 0.0 || ener0 <= 0.0 {
        return IsError::default();
    }
    let sce0 = &cpe.ch[0];
    let sce1 = &cpe.ch[1];
    let size = sce0.ics.swb_size(g).min(128);
    let b = (w * 16 + g) & 127;
    let lambda = ctx.lambda;
    let mut l34: Arr<f32, 128> = Arr::new(0.0);
    let mut r34: Arr<f32, 128> = Arr::new(0.0);
    let mut is: Arr<f32, 128> = Arr::new(0.0);
    let mut i34: Arr<f32, 128> = Arr::new(0.0);
    let mut dist1 = 0.0_f32;
    let mut dist2 = 0.0_f32;
    let scale = f64::from(ener0 / ener01).sqrt();
    for w2 in 0..sce0.ics.group_len(w) {
        let band = |ch: usize| {
            ctx.psy
                .ch
                .get(ctx.cur_channel + ch)
                .and_then(|c| c.psy_bands.as_slice().get((w + w2) * 16 + g))
                .copied()
                .unwrap_or_default()
        };
        let band0 = band(0);
        let band1 = band(1);
        let is_sf_idx = 1.max(sce0.sf_idx[b] - 4);
        let e01_34 = phase as f32 * pos_pow34(ener1 / ener0);
        let minthr = ffmin(band0.threshold, band1.threshold);
        let off = start + (w + w2) * 128;
        let l = sce0.coeffs.as_slice().get(off..).unwrap_or(&[]);
        let r = sce1.coeffs.as_slice().get(off..).unwrap_or(&[]);
        for i in 0..size {
            let li = l.get(i).copied().unwrap_or(0.0);
            let ri = r.get(i).copied().unwrap_or(0.0);
            is[i] = (f64::from(li + phase as f32 * ri) * scale) as f32;
        }
        abs_pow34(&mut l34[..size], l);
        abs_pow34(&mut r34[..size], r);
        abs_pow34(&mut i34[..size], &is[..size]);
        let maxval = find_max_val(1, size, &i34[..size]);
        let is_band_type = find_min_book(&ctx.tables, maxval, is_sf_idx);
        dist1 += quantize_band_cost(
            &mut ctx.q,
            &ctx.tables,
            &BandCost::scaled(
                l,
                &l34[..size],
                size,
                sce0.sf_idx[b],
                sce0.band_type[b],
                lambda / band0.threshold,
            ),
        )
        .0;
        dist1 += quantize_band_cost(
            &mut ctx.q,
            &ctx.tables,
            &BandCost::scaled(
                r,
                &r34[..size],
                size,
                sce1.sf_idx[b],
                sce1.band_type[b],
                lambda / band1.threshold,
            ),
        )
        .0;
        dist2 += quantize_band_cost(
            &mut ctx.q,
            &ctx.tables,
            &BandCost::scaled(
                &is[..size],
                &i34[..size],
                size,
                is_sf_idx,
                is_band_type,
                lambda / minthr,
            ),
        )
        .0;
        let mut dist_spec_err = 0.0_f32;
        for i in 0..size {
            dist_spec_err += (l34[i] - i34[i]) * (l34[i] - i34[i]);
            dist_spec_err += (r34[i] - i34[i] * e01_34) * (r34[i] - i34[i] * e01_34);
        }
        dist_spec_err *= lambda / minthr;
        dist2 += dist_spec_err;
    }
    IsError {
        pass: dist2 <= dist1,
        phase,
        error: dist2 - dist1,
        ener01,
    }
}

/// `ff_aac_search_for_is`.
pub(crate) fn search_for_is(ctx: &mut Ctx, cpe: &mut Cpe) {
    if !cpe.common_window {
        return;
    }
    let mut nextband1: Arr<u8, 128> = Arr::new(0);
    let freq_mult = ctx.sample_rate as f32 / (1024.0 / cpe.ch[0].ics.num_windows as f32) / 2.0;
    init_nextband_map(&cpe.ch[1], &mut nextband1);
    let mut prev_sf1 = -1;
    let mut prev_bt = -1;
    let mut prev_is = 0_u8;
    let mut count = 0;
    let num_windows = cpe.ch[0].ics.num_windows;
    let num_swb = cpe.ch[0].ics.num_swb;
    let mut w = 0;
    while w < num_windows {
        let gl = cpe.ch[0].ics.group_len(w);
        let mut start = 0;
        for g in 0..num_swb {
            let b = (w * 16 + g) & 127;
            let size = cpe.ch[0].ics.swb_size(g);
            if start as f32 * freq_mult > INT_STEREO_LOW_LIMIT * (ctx.lambda / 170.0)
                && cpe.ch[0].band_type[b] != NOISE_BT
                && cpe.ch[0].zeroes[b] == 0
                && cpe.ch[1].band_type[b] != NOISE_BT
                && cpe.ch[1].zeroes[b] == 0
                && sfdelta_can_remove_band(&cpe.ch[1], &nextband1, prev_sf1, b)
            {
                let (mut ener0, mut ener1, mut ener01, mut ener01p) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
                for w2 in 0..gl {
                    for i in 0..size {
                        let k = start + (w + w2) * 128 + i;
                        let coef0 = cpe.ch[0].coeffs.as_slice().get(k).copied().unwrap_or(0.0);
                        let coef1 = cpe.ch[1].coeffs.as_slice().get(k).copied().unwrap_or(0.0);
                        ener0 += coef0 * coef0;
                        ener1 += coef1 * coef1;
                        ener01 += (coef0 + coef1) * (coef0 + coef1);
                        ener01p += (coef0 - coef1) * (coef0 - coef1);
                    }
                }
                let ph_err1 = is_encoding_err(ctx, cpe, start, w, g, (ener0, ener1, ener01p), -1);
                let ph_err2 = is_encoding_err(ctx, cpe, start, w, g, (ener0, ener1, ener01), 1);
                let best = if ph_err1.pass && ph_err1.error < ph_err2.error {
                    ph_err1
                } else {
                    ph_err2
                };
                if best.pass {
                    cpe.is_mask[b] = 1;
                    cpe.ms_mask[b] = 0;
                    cpe.ch[0].is_ener[b] = f64::from(ener0 / best.ener01).sqrt() as f32;
                    cpe.ch[1].is_ener[b] = ener0 / ener1;
                    cpe.ch[1].band_type[b] = if best.phase > 0 { INTENSITY_BT } else { INTENSITY_BT2 };
                    if prev_is != 0 && prev_bt != cpe.ch[1].band_type[b] {
                        cpe.ms_mask[b] = 1;
                        cpe.ch[1].band_type[b] = if best.phase > 0 { INTENSITY_BT2 } else { INTENSITY_BT };
                    }
                    prev_bt = cpe.ch[1].band_type[b];
                    count += 1;
                }
            }
            if cpe.ch[1].zeroes[b] == 0 && cpe.ch[1].band_type[b] < RESERVED_BT {
                prev_sf1 = cpe.ch[1].sf_idx[b];
            }
            prev_is = cpe.is_mask[b];
            start += size;
        }
        w += gl;
    }
    cpe.is_mode = count != 0;
}
