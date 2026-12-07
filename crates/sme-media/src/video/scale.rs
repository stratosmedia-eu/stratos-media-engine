// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2024 Niklas Haas
// Copyright (C) 2001-2003 Michael Niedermayer <michaelni@gmx.at>
// Copyright (C) 2001-2011 Michael Niedermayer <michaelni@gmx.at>
// Copyright (C) 2001-2012 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: ported to Rust, bicubic yuv420p resize only, C path only, 2026-11-05.
// Derived from: ffmpeg/libswscale/utils.c @ 1041abdc962f
// Derived from: ffmpeg/libswscale/swscale.c @ 1041abdc962f
// Derived from: ffmpeg/libswscale/output.c @ 1041abdc962f
//! The software scaler for `-vf scale=W:H` on `yuv420p` (VID-01): libswscale's default (`bicubic`, B = 0, C = 0.6),
//! the **C path only** (VID-01b: only C is ported, never assembly or SIMD). The output is byte-identical to the
//! reference run without CPU extensions (`-cpuflags 0`), not to its default SIMD build, whose vertical pass rounds
//! differently (`pmulhw`).
//!
//! What the reference's C path does, step by step (FFmpeg 8.1.3, jellyfin-ffmpeg 8.1.3-1):
//! - `initFilter` builds one filter per output column (horizontal, sum 1 << 14) and per output row (vertical,
//!   sum 1 << 12) in 64-bit fixed point (no tap alignment without CPU extensions), trims near-zero taps, folds taps
//!   outside the picture onto the edge sample and normalises with error diffusion.
//! - The horizontal pass (`hScale8To15_c`) turns 8-bit samples into 15-bit intermediates: `min(sum >> 7, 32767)`.
//! - The vertical pass is `yuv2planeX_8_c` for every row (`(64 << 12 + sum) >> 19`, unsigned saturation), or
//!   `yuv2plane1_8_c` (`(sample + 64) >> 7`) when the filter has one tap (unscaled height). The dither of an 8-bit
//!   source is the flat 64 (`sws_pb_64`).
//! - Chroma is sited at the centre (`get_local_pos` with `AVCHROMA_LOC_CENTER`, the y4m `420jpeg` siting).
//!
//! Sizes whose filters exceed libswscale's limit (`RETCODE_USE_CASCADE`) are refused: the reference scales them in
//! two steps, which is not ported.

use std::fmt;

/// The largest width or height the scaler accepts. Keeps every 64-bit product in `init_filter` far from overflow
/// (the widest is `d * dst` with `d < 2^31 * taps`) and bounds the line buffers; 16384 is above every video size a
/// media server sends (8K is 7680 x 4320).
pub const MAX_DIMENSION: u32 = 16384;

/// libswscale's `SWS_MAX_FILTER_SIZE`: a filter at least this long makes the reference cascade (not ported).
const MAX_FILTER_SIZE: usize = 256;

/// `SWS_MAX_REDUCE_CUTOFF`: taps whose running magnitude stays below this fraction of one are trimmed.
const MAX_REDUCE_CUTOFF: f64 = 0.002;

/// Why a scale is not done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScaleError {
    /// A width or height is 0 or above [`MAX_DIMENSION`].
    Dimension,
    /// The ratio needs a filter of [`MAX_FILTER_SIZE`] taps or more (the reference cascades).
    Cascade,
    /// A plane buffer does not have the size the dimensions say.
    Buffer,
}

impl fmt::Display for ScaleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dimension => write!(f, "a width or height outside 1..={MAX_DIMENSION}"),
            Self::Cascade => write!(f, "a scale ratio the reference does in two steps"),
            Self::Buffer => write!(f, "a plane of the wrong size"),
        }
    }
}

impl std::error::Error for ScaleError {}

/// One direction's filter: `size` taps per output sample starting at `pos[i]` in the source.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Filter {
    size: usize,
    pos: Vec<usize>,
    coef: Vec<i16>,
}

/// libavutil's `av_log2` for a non-negative value (0 for 0).
fn log2(v: i64) -> i64 {
    if v <= 1 { 0 } else { 63 - i64::from(v.leading_zeros()) }
}

/// A tap index (below [`MAX_FILTER_SIZE`]) as a signed position offset.
fn wide(j: usize) -> i64 {
    i64::try_from(j).unwrap_or(i64::MAX)
}

/// `ROUNDED_DIV` (rounds half away from zero). `b > 0`.
fn rounded_div(a: i64, b: i64) -> i64 {
    if a >= 0 { (a + (b >> 1)) / b } else { (a - (b >> 1)) / b }
}

/// `initFilter` for `SWS_BICUBIC` with the default parameters. `src`, `dst` are in 1..=[`MAX_DIMENSION`];
/// `inc` is the 16.16 step, `src_pos`/`dst_pos` the `get_local_pos` sitings.
fn init_filter(inc: i64, src: i64, dst: i64, one: i64, src_pos: i64, dst_pos: i64) -> Result<Filter, ScaleError> {
    let fone: i64 = 1 << (54 - log2(src / dst).min(8));
    let dst_n = usize::try_from(dst).map_err(|_| ScaleError::Dimension)?;
    let mut pos: Vec<i64>;
    let mut size: i64;
    let mut filter: Vec<i64>;
    if (inc - 0x10000).abs() < 10 && src_pos == dst_pos {
        size = 1;
        filter = vec![fone; dst_n];
        pos = (0..dst).collect();
    } else {
        // `scale_algorithms`: bicubic has size factor 4.
        let size_factor = 4;
        size = if inc <= 1 << 16 {
            1 + size_factor
        } else {
            1 + (size_factor * src + dst - 1) / dst
        };
        size = size.min(src - 2).max(1);
        let size_n = usize::try_from(size).map_err(|_| ScaleError::Dimension)?;
        filter = Vec::with_capacity(dst_n * size_n);
        pos = Vec::with_capacity(dst_n);
        // B = 0, C = 0.6 (`(int64_t)(0.6 * (1 << 24))`).
        let b: i64 = 0;
        let c: i64 = 10_066_329;
        let mut x_dst_in_src = ((dst_pos * inc) >> 7) - ((src_pos * 0x10000) >> 7);
        for _ in 0..dst {
            let first = (x_dst_in_src - (size - 2) * (1 << 16)) / (1 << 17);
            pos.push(first);
            for xx in (first..).take(size_n) {
                let mut d = (xx * (1 << 17) - x_dst_in_src).abs() << 13;
                if inc > 1 << 16 {
                    d = d * dst / src;
                }
                let mut coeff = if d >= 1 << 31 {
                    0
                } else {
                    let dd = (d * d) >> 30;
                    let ddd = (dd * d) >> 30;
                    if d < 1 << 30 {
                        (12 * (1 << 24) - 9 * b - 6 * c) * ddd
                            + (-18 * (1 << 24) + 12 * b + 6 * c) * dd
                            + (6 * (1 << 24) - 2 * b) * (1 << 30)
                    } else {
                        (-b - 6 * c) * ddd
                            + (6 * b + 30 * c) * dd
                            + (-12 * b - 48 * c) * d
                            + (8 * b + 24 * c) * (1 << 30)
                    }
                };
                coeff /= (1_i64 << 54) / fone;
                filter.push(coeff);
            }
            x_dst_in_src += 2 * inc;
        }
    }
    // No source or destination vector: filter2 is the filter, filterPos moves by 0.
    let f2_size = usize::try_from(size).map_err(|_| ScaleError::Dimension)?;
    let cutoff = MAX_REDUCE_CUTOFF * fone as f64;
    let mut min_size: usize = 0;
    let mut next_pos: Option<i64> = None;
    for (row, p) in filter.chunks_exact_mut(f2_size).zip(pos.iter_mut()).rev() {
        let mut min = f2_size;
        let mut cut: i64 = 0;
        // Shift near-zero taps out on the left (keeping the positions monotonic).
        for _ in 0..f2_size {
            cut += row.first().copied().unwrap_or(0).abs();
            if cut as f64 > cutoff || next_pos.is_some_and(|next| *p >= next) {
                break;
            }
            row.rotate_left(1);
            if let Some(last) = row.last_mut() {
                *last = 0;
            }
            *p += 1;
        }
        // Count near-zero taps on the right.
        cut = 0;
        for &tap in row.iter().skip(1).rev() {
            cut += tap.abs();
            if cut as f64 > cutoff {
                break;
            }
            min -= 1;
        }
        min_size = min_size.max(min);
        next_pos = Some(*p);
    }
    // The C path aligns nothing (`filterAlign` is 1 without CPU extensions).
    let fsize = min_size;
    if fsize >= MAX_FILTER_SIZE {
        return Err(ScaleError::Cascade);
    }
    let mut out: Vec<i64> = vec![0; dst_n * fsize];
    for (o, f) in out.chunks_exact_mut(fsize).zip(filter.chunks_exact(f2_size)) {
        for (a, &b) in o.iter_mut().zip(f) {
            *a = b;
        }
    }
    // Fix the borders: taps left of the picture fold onto its first sample, taps right of it onto its last.
    let fs = wide(fsize);
    for (row, p) in out.chunks_exact_mut(fsize).zip(pos.iter_mut()) {
        if *p < 0 {
            for (j, jj) in (1..fsize).map(|j| (j, wide(j))) {
                let left = usize::try_from((jj + *p).max(0)).unwrap_or(0);
                let tap = row.get(j).copied().unwrap_or(0);
                if let Some(t) = row.get_mut(j) {
                    *t = 0;
                }
                if let Some(t) = row.get_mut(left) {
                    *t += tap;
                }
            }
            *p = 0;
        }
        if *p + fs > src {
            let shift = *p + (fs - src).min(0);
            let mut acc: i64 = 0;
            for (tap, jj) in row.iter_mut().zip(0_i64..) {
                if *p + jj >= src {
                    acc += *tap;
                    *tap = 0;
                }
            }
            let k = usize::try_from(shift).map_err(|_| ScaleError::Dimension)?;
            if k > 0 {
                row.rotate_right(k.min(fsize));
                row.iter_mut().take(k).for_each(|t| *t = 0);
            }
            *p -= shift;
            let at = usize::try_from(src - 1 - *p).map_err(|_| ScaleError::Dimension)?;
            *row.get_mut(at).ok_or(ScaleError::Dimension)? += acc;
        }
        if *p < 0 || *p >= src {
            return Err(ScaleError::Dimension);
        }
    }
    // Normalise with error diffusion.
    let mut coef = Vec::with_capacity(dst_n * fsize);
    for row in out.chunks_exact(fsize) {
        let mut sum: i64 = row.iter().sum();
        sum = (sum + one / 2) / one;
        if sum == 0 {
            sum = 1;
        }
        let mut error: i64 = 0;
        for &tap in row {
            let v = tap + error;
            let int_v = rounded_div(v, sum);
            // Always within 16 bits for a bicubic filter (taps of at most about 1.1 * one).
            coef.push(i16::try_from(int_v).map_err(|_| ScaleError::Cascade)?);
            error = v - int_v * sum;
        }
    }
    let pos = pos
        .into_iter()
        .map(|p| usize::try_from(p).map_err(|_| ScaleError::Dimension))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Filter { size: fsize, pos, coef })
}

/// The flat dither of an 8-bit source (`sws_pb_64`).
const DITHER: i32 = 64;

/// `hScale8To15_c`: one source row to 15-bit intermediates.
fn hscale(src: &[u8], f: &Filter, out: &mut [i16]) {
    for ((o, &p), taps) in out.iter_mut().zip(&f.pos).zip(f.coef.chunks_exact(f.size)) {
        let val: i32 = match src.get(p..p + f.size) {
            Some(window) => window
                .iter()
                .zip(taps)
                .map(|(&s, &c)| i32::from(s) * i32::from(c))
                .sum(),
            // Taps past the edge have weight 0 after `init_filter`'s border fix.
            None => taps
                .iter()
                .enumerate()
                .map(|(j, &c)| i32::from(src.get(p + j).copied().unwrap_or(0)) * i32::from(c))
                .sum(),
        };
        // The C `FFMIN` saturates only above (the sum never falls below the 16-bit range for bicubic).
        *o = i16::try_from((val >> 7).min(32767)).unwrap_or(0);
    }
}

/// Reusable accumulators of one output row (no allocation per row).
#[derive(Debug, Clone)]
struct Scratch {
    acc: Vec<i32>,
}

/// One output row from `taps` source rows (clamped to the picture): `yuv2plane1_8_c` for one tap, else
/// `yuv2planeX_8_c`.
fn vscale(rows: &[i16], src_h: usize, first: usize, taps: &[i16], scratch: &mut Scratch, out: &mut [u8]) {
    let width = out.len();
    let row = |j: usize| {
        let y = (first + j).min(src_h.saturating_sub(1));
        rows.get(y * width..(y + 1) * width).unwrap_or(&[])
    };
    if let [_] = taps {
        for (o, &s) in out.iter_mut().zip(row(0)) {
            *o = clip_u8((i32::from(s) + DITHER) >> 7);
        }
        return;
    }
    scratch.acc.clear();
    scratch.acc.resize(width, DITHER << 12);
    for (j, &c) in taps.iter().enumerate() {
        for (a, &s) in scratch.acc.iter_mut().zip(row(j)) {
            *a = a.wrapping_add(i32::from(s) * i32::from(c));
        }
    }
    for (o, &a) in out.iter_mut().zip(&scratch.acc) {
        *o = clip_u8(a >> 19);
    }
}

fn clip_u8(v: i32) -> u8 {
    u8::try_from(v.clamp(0, 255)).unwrap_or(0)
}

/// The filters of one plane.
#[derive(Debug, Clone)]
struct Plane {
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    h: Filter,
    v: Filter,
    /// Every source row after the horizontal pass, `src_h * dst_w`.
    rows: Vec<i16>,
    scratch: Scratch,
}

impl Plane {
    fn new(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Result<Self, ScaleError> {
        let (sw, sh, dw, dh) = (i64::from(src_w), i64::from(src_h), i64::from(dst_w), i64::from(dst_h));
        let x_inc = ((sw << 16) + (dw >> 1)) / dw;
        let y_inc = ((sh << 16) + (dh >> 1)) / dh;
        // `get_local_pos`: luma and centre-sited chroma are both at 128.
        let h = init_filter(x_inc, sw, dw, 1 << 14, 128, 128)?;
        let v = init_filter(y_inc, sh, dh, 1 << 12, 128, 128)?;
        let size = |n: u32| usize::try_from(n).map_err(|_| ScaleError::Dimension);
        let (src_w, src_h, dst_w, dst_h) = (size(src_w)?, size(src_h)?, size(dst_w)?, size(dst_h)?);
        Ok(Self {
            src_w,
            src_h,
            dst_w,
            dst_h,
            h,
            v,
            rows: vec![0; src_h * dst_w],
            scratch: Scratch {
                acc: Vec::with_capacity(dst_w),
            },
        })
    }

    fn src_len(&self) -> usize {
        self.src_w * self.src_h
    }

    fn dst_len(&self) -> usize {
        self.dst_w * self.dst_h
    }

    /// Scales one plane.
    fn scale(&mut self, src: &[u8], dst: &mut [u8]) {
        for (line, out) in src.chunks_exact(self.src_w).zip(self.rows.chunks_exact_mut(self.dst_w)) {
            hscale(line, &self.h, out);
        }
        for (out, (&first, taps)) in dst
            .chunks_exact_mut(self.dst_w)
            .zip(self.v.pos.iter().zip(self.v.coef.chunks_exact(self.v.size)))
        {
            vscale(&self.rows, self.src_h, first, taps, &mut self.scratch, out);
        }
    }
}

/// A `yuv420p` to `yuv420p` resize with libswscale's default flags.
#[derive(Debug, Clone)]
pub struct Yuv420Scaler {
    luma: Plane,
    chroma: Plane,
}

/// `AV_CEIL_RSHIFT(n, 1)`.
fn half(n: u32) -> u32 {
    n.div_ceil(2)
}

/// The size of one `yuv420p` frame (Y, then U and V at half size rounded up), `None` on overflow.
pub fn yuv420_frame_len(width: u32, height: u32) -> Option<usize> {
    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height).ok()?;
    let cw = usize::try_from(half(width)).ok()?;
    let ch = usize::try_from(half(height)).ok()?;
    w.checked_mul(h)?.checked_add(cw.checked_mul(ch)?.checked_mul(2)?)
}

impl Yuv420Scaler {
    /// Builds the filters, or says why the reference would not scale this way.
    pub fn new(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Result<Self, ScaleError> {
        if [src_w, src_h, dst_w, dst_h]
            .iter()
            .any(|&n| n == 0 || n > MAX_DIMENSION)
        {
            return Err(ScaleError::Dimension);
        }
        let luma = Plane::new(src_w, src_h, dst_w, dst_h)?;
        let chroma = Plane::new(half(src_w), half(src_h), half(dst_w), half(dst_h))?;
        Ok(Self { luma, chroma })
    }

    /// Scales one frame (`src` and `dst` are whole `yuv420p` frames of the two sizes).
    pub fn scale(&mut self, src: &[u8], dst: &mut [u8]) -> Result<(), ScaleError> {
        let (ys, cs) = (self.luma.src_len(), self.chroma.src_len());
        let (yd, cd) = (self.luma.dst_len(), self.chroma.dst_len());
        if src.len() != ys + 2 * cs || dst.len() != yd + 2 * cd {
            return Err(ScaleError::Buffer);
        }
        let (src_y, src_c) = src.split_at(ys);
        let (src_u, src_v) = src_c.split_at(cs);
        let (dst_y, dst_c) = dst.split_at_mut(yd);
        let (dst_u, dst_v) = dst_c.split_at_mut(cd);
        self.luma.scale(src_y, dst_y);
        self.chroma.scale(src_u, dst_u);
        self.chroma.scale(src_v, dst_v);
        Ok(())
    }
}
