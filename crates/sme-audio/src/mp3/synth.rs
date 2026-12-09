// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) 2010 Michael Niedermayer
// Copyright (c) 2011 Mans Rullgard
// Copyright (c) Stratos Contributors. Modified: reproduce the scalar Layer III transforms and overlap order.
// Derived from: ffmpeg/libavcodec/dct32_template.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodsp.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodsp_data.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodsp_template.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodec_float.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodec_template.c @ 1041abdc962f

//! Scalar Layer III hybrid and polyphase synthesis.

use super::dct;
use super::dequant::IMDCT_SCALAR;
use super::syntax::{Granule, SAMPLES};
use std::f64::consts::PI;
use std::sync::LazyLock;

const HALF_WINDOW: [i32; 257] = [
    0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3, -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10, -11, -13, -14, -16,
    -17, -19, -21, -24, -26, -29, -31, -35, -38, -41, -45, -49, -53, -58, -63, -68, -73, -79, -85, -91, -97, -104,
    -111, -117, -125, -132, -139, -147, -154, -161, -169, -176, -183, -190, -196, -202, -208, 213, 218, 222, 225, 227,
    228, 228, 227, 224, 221, 215, 208, 200, 189, 177, 163, 146, 127, 106, 83, 57, 29, -2, -36, -72, -111, -153, -197,
    -244, -294, -347, -401, -459, -519, -581, -645, -711, -779, -848, -919, -991, -1064, -1137, -1210, -1283, -1356,
    -1428, -1498, -1567, -1634, -1698, -1759, -1817, -1870, -1919, -1962, -2001, -2032, -2057, -2075, -2085, -2087,
    -2080, -2063, 2037, 2000, 1952, 1893, 1822, 1739, 1644, 1535, 1414, 1280, 1131, 970, 794, 605, 402, 185, -45, -288,
    -545, -814, -1095, -1388, -1692, -2006, -2330, -2663, -3004, -3351, -3705, -4063, -4425, -4788, -5153, -5517,
    -5879, -6237, -6589, -6935, -7271, -7597, -7910, -8209, -8491, -8755, -8998, -9219, -9416, -9585, -9727, -9838,
    -9916, -9959, -9966, -9935, -9863, -9750, -9592, -9389, -9139, -8840, -8492, -8092, -7640, -7134, 6574, 5959, 5288,
    4561, 3776, 2935, 2037, 1082, 70, -998, -2122, -3300, -4533, -5818, -7154, -8540, -9975, -11455, -12980, -14548,
    -16155, -17799, -19478, -21189, -22929, -24694, -26482, -28289, -30112, -31947, -33791, -35640, -37489, -39336,
    -41176, -43006, -44821, -46617, -48390, -50137, -51853, -53534, -55178, -56778, -58333, -59838, -61289, -62684,
    -64019, -65290, -66494, -67629, -68692, -69679, -70590, -71420, -72169, -72835, -73415, -73908, -74313, -74630,
    -74856, -74992, 75038,
];

// The two scalar antialias coefficients used by the float decoder.
const ANTIALIAS: [(f32, f32); 8] = [
    (0.857_492_9, -0.514_495_8),
    (0.881_742, -0.471_732),
    (0.949_628_65, -0.313_377_47),
    (0.983_314_6, -0.181_913_2),
    (0.995_517_8, -0.094_574_19),
    (0.999_160_6, -0.040_965_583),
    (0.999_899_2, -0.014_198_569),
    (0.999_993_15, -0.003_699_974_6),
];

struct Windows {
    long: [[f32; 36]; 4],
    short: [f32; 12],
    polyphase: [f32; 512],
}

static WINDOWS: LazyLock<Windows> = LazyLock::new(|| {
    let mdct = |i: usize, window: f64| {
        // FFmpeg merges the last transform stage into the window. Its tables are calculated in double precision.
        let angle = PI * (2 * i + 19) as f64 / 72.0;
        (window * (0.5 * IMDCT_SCALAR / angle.cos()) / 32.0) as f32
    };
    let normal = |i: usize| (PI * (i as f64 + 0.5) / 36.0).sin();
    let short = |i: usize| (PI * (i as f64 + 0.5) / 12.0).sin();
    Windows {
        long: std::array::from_fn(|mode| {
            std::array::from_fn(|i| {
                let window = match (mode, i) {
                    (1, 18..=23) | (3, 12..=17) => 1.0,
                    (1, 24..=29) => short(i - 18),
                    (3, 6..=11) => short(i - 6),
                    (1, 30..=35) | (3, 0..=5) => 0.0,
                    _ => normal(i),
                };
                mdct(i, window)
            })
        }),
        short: std::array::from_fn(|i| mdct(3 * i + 1, normal(3 * i + 1))),
        polyphase: std::array::from_fn(|i| {
            let mirror = i.min(512 - i);
            let value = HALF_WINDOW.get(mirror).copied().unwrap_or_default() as f32 / (1u64 << 39) as f32;
            if i > 256 && i % 64 != 0 { -value } else { value }
        }),
    }
});

pub(super) struct Synthesis {
    overlap: [[f32; 18]; 32],
    previous: [f32; 512],
    offset: usize,
}

impl Default for Synthesis {
    fn default() -> Self {
        Self {
            overlap: [[0.0; 18]; 32],
            previous: [0.0; 512],
            offset: 0,
        }
    }
}

impl Synthesis {
    pub(super) fn granule(&mut self, g: Granule, mut spectrum: [f32; SAMPLES], output: &mut Vec<f32>) -> Option<()> {
        let windows = &*WINDOWS;
        let aliases = if g.block_type == 2 { usize::from(g.mixed) } else { 31 };
        for band in 1..=aliases {
            let (left, right) = spectrum.split_at_mut_checked(band * 18)?;
            for ((left, right), &(cs, ca)) in left.iter_mut().rev().zip(right).zip(&ANTIALIAS) {
                (*left, *right) = (*left * cs - *right * ca, *left * ca + *right * cs);
            }
        }
        // `compute_imdct` checks the spectral lanes as bit patterns and always transforms the first two bands.
        let limit = spectrum
            .iter()
            .rposition(|sample| sample.to_bits() != 0)
            .map_or(2, |i| (i / 18 + 1).max(2));
        let long = if g.block_type == 2 {
            2 * usize::from(g.mixed)
        } else {
            limit
        };
        let mut subbands = [[0.0; 32]; 18];
        for (band, (samples, delayed)) in spectrum.chunks_exact(18).zip(&mut self.overlap).enumerate() {
            let samples: &[f32; 18] = samples.try_into().ok()?;
            let inverted = band % 2 != 0;
            let block = if band < long {
                let mode = if g.mixed && band < 2 { 0 } else { g.block_type };
                imdct36(*samples, delayed, windows.long.get(mode)?, inverted)?
            } else if band < limit {
                short_blocks(samples, delayed, &windows.short, inverted)
            } else {
                std::mem::replace(delayed, [0.0; 18])
            };
            for (row, value) in subbands.iter_mut().zip(block) {
                *row.get_mut(band)? = value;
            }
        }
        for row in subbands {
            self.filter(row, &windows.polyphase, output)?;
        }
        Some(())
    }

    fn filter(&mut self, input: [f32; 32], window: &[f32; 512], output: &mut Vec<f32>) -> Option<()> {
        let offset = self.offset;
        self.previous
            .get_mut(offset..offset + 32)?
            .copy_from_slice(&dct::transform(input)?);
        let previous = |i| self.previous.get((offset + i) & 511).copied().unwrap_or_default();
        let window = |i| window.get(i).copied().unwrap_or_default();
        let mut samples = [0.0; 32];
        for group in (0..512).step_by(64) {
            samples[0] += window(group) * previous(group + 16);
        }
        for group in (0..512).step_by(64) {
            samples[0] -= window(group + 32) * previous(group + 48);
        }
        let (low, high) = samples.split_at_mut(16);
        for ((j, low), high) in low.iter_mut().enumerate().skip(1).zip(high.iter_mut().rev()) {
            let mut first = 0.0;
            let mut second = 0.0;
            for group in (0..512).step_by(64) {
                let value = previous(group + 16 + j);
                first += window(group + j) * value;
                second -= window(group + 32 - j) * value;
            }
            for group in (0..512).step_by(64) {
                let value = previous(group + 48 - j);
                first -= window(group + 32 + j) * value;
                second -= window(group + 64 - j) * value;
            }
            *low = first;
            *high = 0.0 + second;
        }
        for group in (0..512).step_by(64) {
            samples[16] -= window(group + 48) * previous(group + 32);
        }
        output.extend(samples);
        self.offset = offset.wrapping_sub(32) & 511;
        Some(())
    }
}

fn inverse9([x0, x1, x2, x3, x4, x5, x6, x7, x8]: [f32; 9]) -> [f32; 9] {
    const C1: f32 = 0.984_807_7;
    const C2: f32 = 0.939_692_6;
    const C3: f32 = 0.866_025_4;
    const C4: f32 = 0.766_044_44;
    const C5: f32 = 0.642_787_64;
    const C7: f32 = 0.342_020_15;
    const C8: f32 = 0.173_648_18;
    let t2 = x4 + x8 - x2;
    let t3 = x0 + x6 * 0.5;
    let t1 = x0 - x6;
    let tmp3 = t1 - t2 * 0.5;
    let tmp8 = t1 + t2;

    let t0 = C2 * (x2 + x4);
    let t1 = -C8 * (x4 - x8);
    let t2 = -C4 * (x2 + x8);
    let tmp5 = t3 - t0 - t2;
    let tmp1 = t3 + t0 + t1;
    let tmp7 = t3 + t2 - t1;

    let tmp2 = -C3 * (x5 + x7 - x1);
    let t2 = C1 * (x1 + x5);
    let t3 = -C7 * (x5 - x7);
    let t0 = C3 * x3;
    let t1 = -C5 * (x1 + x7);
    [
        t2 + t3 + t0,
        tmp1,
        tmp2,
        tmp3,
        t3 - t1 - t0,
        tmp5,
        t2 + t1 - t0,
        tmp7,
        tmp8,
    ]
}

fn imdct36(mut samples: [f32; 18], delayed: &mut [f32; 18], win: &[f32; 36], inverted: bool) -> Option<[f32; 18]> {
    for i in (1..18).rev() {
        let (left, right) = samples.split_at_mut_checked(i)?;
        *right.first_mut()? += left.last().copied()?;
    }
    for i in (3..18).step_by(2).rev() {
        let (left, right) = samples.split_at_mut_checked(i)?;
        *right.first_mut()? += left.get(i - 2).copied()?;
    }
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, q, r] = samples;
    let even = inverse9([a, c, e, g, i, k, m, o, q]);
    let odd = inverse9([b, d, f, h, j, l, n, p, r]);
    const ICOS: [f32; 9] = [
        0.501_909_9,
        0.517_638_1,
        0.551_688_97,
        0.610_387_27,
        std::f32::consts::FRAC_1_SQRT_2,
        0.871_723_4,
        1.183_100_8,
        1.931_851_6,
        5.736_856_5,
    ];
    let coefficient = |i: usize| win.get(i).copied().map(|w| if inverted && i % 2 != 0 { -w } else { w });
    let mut out = [0.0; 18];
    let mut overlap = |a: usize, b: usize, low: f32, high: f32| -> Option<()> {
        for i in [a, b] {
            let old = delayed.get_mut(i)?;
            *out.get_mut(i)? = coefficient(i)? * low + *old;
            *old = coefficient(i + 18)? * high;
        }
        Some(())
    };
    for (j, ((even, odd), (&left, &right))) in even
        .chunks_exact(2)
        .zip(odd.chunks_exact(2))
        .zip(ICOS.iter().zip(ICOS.iter().rev()))
        .enumerate()
    {
        let [a, b] = even else { return None };
        let [c, d] = odd else { return None };
        let s0 = b + a;
        let s2 = b - a;
        let s1 = left * (d + c);
        let s3 = right * (d - c);
        overlap(9 + j, 8 - j, s0 - s1, s0 + s1)?;
        overlap(17 - j, j, s2 - s3, s2 + s3)?;
    }
    let s0 = even[8];
    let s1 = ICOS[4] * odd[8];
    overlap(13, 4, s0 - s1, s0 + s1)?;
    Some(out)
}

fn imdct12([x0, x1, x2, x3, x4, x5]: [f32; 6]) -> [f32; 12] {
    const C3: f32 = 0.866_025_4;
    const C4: f32 = std::f32::consts::FRAC_1_SQRT_2;
    const C5: f32 = 0.517_638_1;
    const C6: f32 = 1.931_851_6;
    let in1 = x1 + x0;
    let in2 = C3 * (x2 + x1);
    let in3 = (2.0 * C3) * ((x3 + x2) + in1);
    let in4 = x4 + x3;
    let mut in5 = (x5 + x4) + (x3 + x2);
    let t1 = x0 - in4;
    let t2 = C4 * (in1 - in5);
    let low = t1 - t2;
    let high = t1 + t2;
    let in0 = x0 + in4 * 0.5;
    let middle = in0 + in2;
    in5 += 2.0 * in1;
    let delta = (0.5 * C5) * (in5 + in3);
    let a = middle - delta;
    let b = middle + delta;
    let in0 = in0 - in2;
    let in5 = (0.5 * C6) * (in5 - in3);
    let c = in0 - in5;
    let d = in0 + in5;
    [c, low, a, a, low, c, d, high, b, b, high, d]
}

fn short_blocks(samples: &[f32; 18], delayed: &mut [f32; 18], win: &[f32; 12], inverted: bool) -> [f32; 18] {
    let mut out = *delayed;
    let [a, b, c] = std::array::from_fn(|w| {
        let values = std::array::from_fn(|i| samples.get(3 * i + w).copied().unwrap_or_default());
        let mut result = imdct12(values);
        for (i, (value, &coeff)) in result.iter_mut().zip(win).enumerate() {
            *value *= if inverted && i % 2 != 0 { -coeff } else { coeff };
        }
        result
    });
    for (output, (&first, &second)) in out[6..12].iter_mut().zip(a[..6].iter().zip(&delayed[6..12])) {
        *output = first + second;
    }
    for (output, (&first, &second)) in out[12..].iter_mut().zip(b[..6].iter().zip(&a[6..])) {
        *output = first + second;
    }
    for (next, (&first, &second)) in delayed[..6].iter_mut().zip(c[..6].iter().zip(&b[6..])) {
        *next = first + second;
    }
    delayed[6..12].copy_from_slice(&c[6..]);
    delayed[12..].fill(0.0);
    out
}
