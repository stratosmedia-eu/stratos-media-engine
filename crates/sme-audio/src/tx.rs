// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Lynne
// Copyright (c) 2008 Loren Merritt
// Copyright (c) 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust (power-of-two MDCT, float and int32), 2026-10-30.
// Derived from: ffmpeg/libavutil/tx_template.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/tx_priv.h @ 1041abdc962f
// Derived from: ffmpeg/libavutil/tx.c @ 1041abdc962f
//! The MDCT of FFmpeg's `libavutil/tx`, for the lengths the AC-3 codec uses and every other power of two: the
//! forward transform (`2 * len` inputs, `len` outputs) and the inverse (`len` inputs, `len` outputs, the first half
//! of the full inverse; the second is its mirror), in `f32` and in `i32` (31-bit fixed point, the integer transform
//! `AV_TX_INT32_MDCT`). It is the portable C path: a power-of-two split-radix FFT of `len / 2` complex points
//! wrapped by the pre and post rotation of `ff_tx_mdct_init`. Arithmetic is the same operation for operation, so
//! the integer transform is bit exact with FFmpeg's C code; SIMD later, with a benchmark.

use std::fmt;

/// Longest MDCT supported (coefficients); FFmpeg's limit is 2^17.
pub const MAX_MDCT_LEN: usize = 1 << 16;
/// Shortest MDCT supported: the sub-transform has two points.
pub const MIN_MDCT_LEN: usize = 4;

/// A transform could not be built or run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxError {
    /// What was wrong.
    pub reason: &'static str,
}

impl fmt::Display for TxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid transform: {}", self.reason)
    }
}

impl std::error::Error for TxError {}

const BAD_LEN: TxError = TxError {
    reason: "length is not a power of two within the supported range",
};
const SHORT: TxError = TxError {
    reason: "buffer length does not match the transform",
};
const INTERNAL: TxError = TxError {
    reason: "internal table missing",
};

/// A complex sample (`TXComplex`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cx<T> {
    /// Real part.
    pub re: T,
    /// Imaginary part.
    pub im: T,
}

/// The arithmetic of one sample type: the `CMUL`, `BF`, `FOLD` and `RESCALE` macros of `tx_priv.h`.
pub trait Sample: Copy + Default + PartialEq + fmt::Debug {
    /// `RESCALE`: a table value computed in double precision, as stored in the sample type.
    fn rescale(x: f64) -> Self;
    /// Addition (wrapping for the integer type, like C `unsigned` arithmetic).
    fn add(self, other: Self) -> Self;
    /// Subtraction (wrapping for the integer type).
    fn sub(self, other: Self) -> Self;
    /// Negation (wrapping for the integer type).
    fn neg(self) -> Self;
    /// `CMUL(dre, dim, are, aim, bre, bim)` returning `(dre, dim)`; the integer type rounds the 64-bit sums.
    fn cmul(are: Self, aim: Self, bre: Self, bim: Self) -> (Self, Self);
    /// `FOLD(x, y)`: the sum of two input samples; the integer type adds a rounding bias and drops 6 bits.
    fn fold(x: Self, y: Self) -> Self;
}

impl Sample for f32 {
    fn rescale(x: f64) -> Self {
        x as f32
    }
    fn add(self, other: Self) -> Self {
        self + other
    }
    fn sub(self, other: Self) -> Self {
        self - other
    }
    fn neg(self) -> Self {
        -self
    }
    fn cmul(are: Self, aim: Self, bre: Self, bim: Self) -> (Self, Self) {
        (are * bre - aim * bim, are * bim + aim * bre)
    }
    fn fold(x: Self, y: Self) -> Self {
        x + y
    }
}

impl Sample for i32 {
    fn rescale(x: f64) -> Self {
        // av_clip64(llrintf(x * 2147483648.0), INT32_MIN, INT32_MAX): llrintf takes a float, so the product is
        // first rounded to single precision.
        let scaled = ((x * 2_147_483_648.0) as f32).round_ties_even() as i64;
        i32::try_from(scaled.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or(0)
    }
    fn add(self, other: Self) -> Self {
        self.wrapping_add(other)
    }
    fn sub(self, other: Self) -> Self {
        self.wrapping_sub(other)
    }
    fn neg(self) -> Self {
        self.wrapping_neg()
    }
    fn cmul(are: Self, aim: Self, bre: Self, bim: Self) -> (Self, Self) {
        let (are, aim, bre, bim) = (i64::from(are), i64::from(aim), i64::from(bre), i64::from(bim));
        let re = (bre * are - bim * aim + 0x4000_0000) >> 31;
        let im = (bim * are + bre * aim + 0x4000_0000) >> 31;
        // `(int)` of the 64-bit result: the low 32 bits, as in C.
        (re as i32, im as i32)
    }
    fn fold(x: Self, y: Self) -> Self {
        x.wrapping_add(y).wrapping_add(32) >> 6
    }
}

/// `BF(x, y, a, b)`: `x = a - b`, `y = a + b`.
fn bf<T: Sample>(a: T, b: T) -> (T, T) {
    (a.sub(b), a.add(b))
}

/// `BUTTERFLIES(a0, a1, a2, a3)` with the four temporaries `[t1, t2, t5, t6]` the caller computed.
fn butterflies<T: Sample>(a0: &mut Cx<T>, a1: &mut Cx<T>, a2: &mut Cx<T>, a3: &mut Cx<T>, [t1, t2, t5, t6]: [T; 4]) {
    let (r0, i0, r1, i1) = (a0.re, a0.im, a1.re, a1.im);
    let (t3, t5) = bf(t5, t1);
    (a2.re, a0.re) = bf(r0, t5);
    (a3.im, a1.im) = bf(i1, t3);
    let (t4, t6) = bf(t2, t6);
    (a3.re, a1.re) = bf(r1, t4);
    (a2.im, a0.im) = bf(i0, t6);
}

/// `TRANSFORM(a0, a1, a2, a3, wre, wim)`.
fn transform<T: Sample>(a0: &mut Cx<T>, a1: &mut Cx<T>, a2: &mut Cx<T>, a3: &mut Cx<T>, wre: T, wim: T) {
    let (t1, t2) = T::cmul(a2.re, a2.im, wre, wim.neg());
    let (t5, t6) = T::cmul(a3.re, a3.im, wre, wim);
    butterflies(a0, a1, a2, a3, [t1, t2, t5, t6]);
}

fn fft2<T: Sample>(z: &mut [Cx<T>]) -> Result<(), TxError> {
    let [a, b] = z else { return Err(INTERNAL) };
    let (tre, dre) = bf(a.re, b.re);
    let (tim, dim) = bf(a.im, b.im);
    *a = Cx { re: dre, im: dim };
    *b = Cx { re: tre, im: tim };
    Ok(())
}

fn fft4<T: Sample>(z: &mut [Cx<T>]) -> Result<(), TxError> {
    let [s0, s1, s2, s3] = z else { return Err(INTERNAL) };
    let (t3, t1) = bf(s0.re, s1.re);
    let (t8, t6) = bf(s3.re, s2.re);
    let (d2r, d0r) = bf(t1, t6);
    let (t4, t2) = bf(s0.im, s1.im);
    let (t7, t5) = bf(s2.im, s3.im);
    let (d3i, d1i) = bf(t4, t8);
    let (d3r, d1r) = bf(t3, t7);
    let (d2i, d0i) = bf(t2, t5);
    *s0 = Cx { re: d0r, im: d0i };
    *s1 = Cx { re: d1r, im: d1i };
    *s2 = Cx { re: d2r, im: d2i };
    *s3 = Cx { re: d3r, im: d3i };
    Ok(())
}

fn fft8<T: Sample>(z: &mut [Cx<T>], tab8: &[T]) -> Result<(), TxError> {
    let cos = *tab8.get(1).ok_or(INTERNAL)?;
    let (low, high) = z.split_at_mut_checked(4).ok_or(INTERNAL)?;
    fft4(low)?;
    let [s4, s5, s6, s7] = high else { return Err(INTERNAL) };
    let (t1, d5r) = bf(s4.re, s5.re.neg());
    let (t2, d5i) = bf(s4.im, s5.im.neg());
    let (t5, d7r) = bf(s6.re, s7.re.neg());
    let (t6, d7i) = bf(s6.im, s7.im.neg());
    s5.re = d5r;
    s5.im = d5i;
    s7.re = d7r;
    s7.im = d7i;
    let [d0, d1, d2, d3] = low else { return Err(INTERNAL) };
    butterflies(d0, d2, s4, s6, [t1, t2, t5, t6]);
    transform(d1, d3, s5, s7, cos, cos);
    Ok(())
}

fn fft16<T: Sample>(z: &mut [Cx<T>], tab8: &[T], tab16: &[T]) -> Result<(), TxError> {
    let c1 = *tab16.get(1).ok_or(INTERNAL)?;
    let c2 = *tab16.get(2).ok_or(INTERNAL)?;
    let c3 = *tab16.get(3).ok_or(INTERNAL)?;
    let (first, rest) = z.split_at_mut_checked(8).ok_or(INTERNAL)?;
    let (second, third) = rest.split_at_mut_checked(4).ok_or(INTERNAL)?;
    fft8(first, tab8)?;
    fft4(second)?;
    fft4(third)?;

    let [d0, d1, d2, d3, d4, d5, d6, d7] = first else {
        return Err(INTERNAL);
    };
    let [d8, d9, d10, d11] = second else {
        return Err(INTERNAL);
    };
    let [d12, d13, d14, d15] = third else {
        return Err(INTERNAL);
    };
    let (t1, t2, t5, t6) = (d8.re, d8.im, d12.re, d12.im);
    butterflies(d0, d4, d8, d12, [t1, t2, t5, t6]);
    transform(d2, d6, d10, d14, c2, c2);
    transform(d1, d5, d9, d13, c1, c3);
    transform(d3, d7, d11, d15, c3, c1);
    Ok(())
}

/// `ff_tx_fft_sr_combine`: merges the three sub-transforms of a split-radix step; `len` is `n / 8`.
fn sr_combine<T: Sample>(z: &mut [Cx<T>], cos: &[T], len: usize) -> Result<(), TxError> {
    let o1 = 2 * len;
    let (q0, rest) = z.split_at_mut_checked(o1).ok_or(INTERNAL)?;
    let (q1, rest) = rest.split_at_mut_checked(o1).ok_or(INTERNAL)?;
    let (q2, q3) = rest.split_at_mut_checked(o1).ok_or(INTERNAL)?;
    let cos_head = cos.get(..o1).ok_or(INTERNAL)?;
    let wim_all = cos.get(..=o1).ok_or(INTERNAL)?;
    let blocks = q0
        .chunks_exact_mut(8)
        .zip(q1.chunks_exact_mut(8))
        .zip(q2.chunks_exact_mut(8))
        .zip(q3.chunks_exact_mut(8))
        .zip(cos_head.chunks_exact(8))
        .zip(wim_all.rchunks_exact(8));
    for (((((b0, b1), b2), b3), c), w) in blocks {
        let ([z0, z1, z2, z3, z4, z5, z6, z7], [p0, p1, p2, p3, p4, p5, p6, p7]) = (b0, b1) else {
            return Err(INTERNAL);
        };
        let ([y0, y1, y2, y3, y4, y5, y6, y7], [x0, x1, x2, x3, x4, x5, x6, x7]) = (b2, b3) else {
            return Err(INTERNAL);
        };
        let [c0, c1, c2, c3, c4, c5, c6, c7] = c else {
            return Err(INTERNAL);
        };
        let [w0, w1, w2, w3, w4, w5, w6, w7] = w else {
            return Err(INTERNAL);
        };
        transform(z0, p0, y0, x0, *c0, *w7);
        transform(z2, p2, y2, x2, *c2, *w5);
        transform(z4, p4, y4, x4, *c4, *w3);
        transform(z6, p6, y6, x6, *c6, *w1);
        transform(z1, p1, y1, x1, *c1, *w6);
        transform(z3, p3, y3, x3, *c3, *w4);
        transform(z5, p5, y5, x5, *c5, *w2);
        transform(z7, p7, y7, x7, *c7, *w0);
    }
    Ok(())
}

/// The power-of-two split-radix FFT in "no shuffle" form (`ff_tx_fft*_ns`): the input is already in the permuted
/// order of [`Mdct`]'s map, the transform runs in place.
#[derive(Debug, Clone)]
struct SrFft<T> {
    /// Cosine tables for the sizes 8, 16, 32, ... (`ff_tx_tab_8`, ...): `n / 4` cosines of `2 pi i / n`, then 0.
    tabs: Vec<Vec<T>>,
}

impl<T: Sample> SrFft<T> {
    fn new(len: usize) -> Self {
        let mut tabs = Vec::new();
        let mut n = 8;
        while n <= len {
            let freq = 2.0 * std::f64::consts::PI / n as f64;
            let mut tab: Vec<T> = (0..n / 4).map(|i| T::rescale((i as f64 * freq).cos())).collect();
            tab.push(T::default());
            tabs.push(tab);
            n *= 2;
        }
        Self { tabs }
    }

    fn tab(&self, n: usize) -> Result<&[T], TxError> {
        let index = usize::try_from(n.trailing_zeros())
            .map_err(|_| INTERNAL)?
            .checked_sub(3)
            .ok_or(INTERNAL)?;
        self.tabs.get(index).map(Vec::as_slice).ok_or(INTERNAL)
    }

    /// The transform of `z.len()` points, a power of two from 2 up.
    fn run(&self, z: &mut [Cx<T>]) -> Result<(), TxError> {
        let n = z.len();
        match n {
            2 => fft2(z),
            4 => fft4(z),
            8 => fft8(z, self.tab(8)?),
            16 => fft16(z, self.tab(8)?, self.tab(16)?),
            _ => {
                // n is checked to be a power of two at construction, so the depth is log2(n) at most.
                let (half, rest) = z.split_at_mut_checked(n / 2).ok_or(INTERNAL)?;
                let (quarter_a, quarter_b) = rest.split_at_mut_checked(n / 4).ok_or(INTERNAL)?;
                self.run(half)?;
                self.run(quarter_a)?;
                self.run(quarter_b)?;
                sr_combine(z, self.tab(n)?, n / 8)
            }
        }
    }
}

/// `split_radix_permutation`: where input `i` of a split-radix transform of `len` points goes.
fn split_radix_permutation(i: usize, len: usize, inverse: bool) -> usize {
    let len = len >> 1;
    if len <= 1 {
        return i & 1;
    }
    if i & len == 0 {
        return split_radix_permutation(i, len, inverse).wrapping_mul(2);
    }
    let len = len >> 1;
    let sign = usize::from(i & len == 0) ^ usize::from(inverse);
    // The C value is an int that can be -1 (4 * 0 + 1 - 2); two's complement wrapping gives the same low bits, and
    // only the low bits are used.
    split_radix_permutation(i, len, inverse)
        .wrapping_mul(4)
        .wrapping_add(1)
        .wrapping_sub(2 * sign)
}

/// `-split_radix_permutation(i, len, inv) & (len - 1)`.
fn revtab_entry(i: usize, len: usize, inverse: bool) -> usize {
    split_radix_permutation(i, len, inverse).wrapping_neg() & (len - 1)
}

/// An MDCT (`AV_TX_*_MDCT`), forward or inverse, of a fixed length.
#[derive(Debug, Clone)]
pub struct Mdct<T> {
    len: usize,
    inverse: bool,
    fft: SrFft<T>,
    /// Permutation applied by the pre-rotation (`s->map`); doubled for the inverse ("saves a multiply").
    map: Vec<usize>,
    /// Pre and post rotation factors (`s->exp`).
    exp: Vec<Cx<T>>,
    scratch: Vec<Cx<T>>,
}

impl<T: Sample> Mdct<T> {
    /// Builds the transform of `len` coefficients (a power of two from 4 to 65536) with the given `scale`, as
    /// `av_tx_init(.., AV_TX_*_MDCT, inverse, len, &scale, 0)` does. A negative scale shifts the phase like FFmpeg.
    ///
    /// # Errors
    /// If `len` is not a supported power of two.
    pub fn new(len: usize, inverse: bool, scale: f32) -> Result<Self, TxError> {
        if !len.is_power_of_two() || !(MIN_MDCT_LEN..=MAX_MDCT_LEN).contains(&len) {
            return Err(BAD_LEN);
        }
        let points = len >> 1;
        let fft = SrFft::new(points);

        // The sub-transform's permutation: scatter for the forward, gather for the inverse.
        let mut map = vec![0_usize; points];
        for i in 0..points {
            let entry = revtab_entry(i, points, inverse);
            if inverse {
                *map.get_mut(i).ok_or(INTERNAL)? = entry;
            } else {
                *map.get_mut(entry).ok_or(INTERNAL)? = i;
            }
        }

        // ff_tx_mdct_gen_exp
        let scale = f64::from(scale);
        let theta = if scale < 0.0 { points as f64 } else { 0.0 } + 1.0 / 8.0;
        let root = scale.abs().sqrt();
        let twiddle = |i: usize| {
            let alpha = std::f64::consts::FRAC_PI_2 * (i as f64 + theta) / points as f64;
            Cx {
                re: T::rescale(alpha.cos() * root),
                im: T::rescale(alpha.sin() * root),
            }
        };
        let exp = if inverse {
            let post: Vec<Cx<T>> = (0..points).map(twiddle).collect();
            let mut exp = Vec::with_capacity(2 * points);
            for &m in &map {
                exp.push(*post.get(m).ok_or(INTERNAL)?);
            }
            exp.extend(post);
            exp
        } else {
            (0..points).map(twiddle).collect()
        };
        if inverse {
            for m in &mut map {
                *m <<= 1;
            }
        }
        Ok(Self {
            len,
            inverse,
            fft,
            map,
            exp,
            scratch: vec![Cx::default(); points],
        })
    }

    /// Number of coefficients.
    pub fn coefficients(&self) -> usize {
        self.len
    }

    /// Runs the transform. Forward: `src` has `2 * len` samples, `dst` gets `len` coefficients. Inverse: `src` has
    /// `len` coefficients, `dst` gets `len` samples (the half of the `2 * len` output that is not its mirror).
    ///
    /// # Errors
    /// If a slice has the wrong length.
    pub fn transform(&mut self, dst: &mut [T], src: &[T]) -> Result<(), TxError> {
        if self.inverse {
            self.run_inverse(dst, src)
        } else {
            self.run_forward(dst, src)
        }
    }

    /// `ff_tx_mdct_fwd`.
    fn run_forward(&mut self, dst: &mut [T], src: &[T]) -> Result<(), TxError> {
        if src.len() != 2 * self.len || dst.len() != self.len {
            return Err(SHORT);
        }
        let len2 = self.len >> 1;
        let len4 = self.len >> 2;
        let len3 = len2 * 3;
        let s = |i: usize| src.get(i).copied().ok_or(SHORT);

        for i in 0..len2 {
            // folding and pre-reindexing
            let k = 2 * i;
            let idx = *self.map.get(i).ok_or(INTERNAL)?;
            let (re, im) = if k < len2 {
                (
                    T::fold(s(len2 + k)?.neg(), s(len2 - 1 - k)?),
                    T::fold(s(len3 + k)?.neg(), s(len3 - 1 - k)?.neg()),
                )
            } else {
                (
                    T::fold(s(len2 + k)?.neg(), s(5 * len2 - 1 - k)?.neg()),
                    T::fold(s(k - len2)?, s(len3 - 1 - k)?.neg()),
                )
            };
            let e = *self.exp.get(i).ok_or(INTERNAL)?;
            let (dre, dim) = T::cmul(re, im, e.re, e.im);
            let z = self.scratch.get_mut(idx).ok_or(INTERNAL)?;
            z.im = dre;
            z.re = dim;
        }

        self.fft.run(&mut self.scratch)?;

        for i in 0..len4 {
            let i0 = len4 + i;
            let i1 = len4 - i - 1;
            let src1 = *self.scratch.get(i1).ok_or(INTERNAL)?;
            let src0 = *self.scratch.get(i0).ok_or(INTERNAL)?;
            let e0 = *self.exp.get(i0).ok_or(INTERNAL)?;
            let e1 = *self.exp.get(i1).ok_or(INTERNAL)?;
            let (a, b) = T::cmul(src0.re, src0.im, e0.im, e0.re);
            *dst.get_mut(2 * i1 + 1).ok_or(SHORT)? = a;
            *dst.get_mut(2 * i0).ok_or(SHORT)? = b;
            let (a, b) = T::cmul(src1.re, src1.im, e1.im, e1.re);
            *dst.get_mut(2 * i0 + 1).ok_or(SHORT)? = a;
            *dst.get_mut(2 * i1).ok_or(SHORT)? = b;
        }
        Ok(())
    }

    /// `ff_tx_mdct_inv`.
    fn run_inverse(&mut self, dst: &mut [T], src: &[T]) -> Result<(), TxError> {
        if src.len() != self.len || dst.len() != self.len {
            return Err(SHORT);
        }
        let len2 = self.len >> 1;
        let len4 = self.len >> 2;

        for i in 0..len2 {
            let k = *self.map.get(i).ok_or(INTERNAL)?;
            let re = *src.get(2 * len2 - 1 - k).ok_or(SHORT)?;
            let im = *src.get(k).ok_or(SHORT)?;
            let e = *self.exp.get(i).ok_or(INTERNAL)?;
            let (zre, zim) = T::cmul(re, im, e.re, e.im);
            *self.scratch.get_mut(i).ok_or(INTERNAL)? = Cx { re: zre, im: zim };
        }

        self.fft.run(&mut self.scratch)?;

        for i in 0..len4 {
            let i0 = len4 + i;
            let i1 = len4 - i - 1;
            let z1 = *self.scratch.get(i1).ok_or(INTERNAL)?;
            let z0 = *self.scratch.get(i0).ok_or(INTERNAL)?;
            let e1 = *self.exp.get(len2 + i1).ok_or(INTERNAL)?;
            let e0 = *self.exp.get(len2 + i0).ok_or(INTERNAL)?;
            let (a, b) = T::cmul(z1.im, z1.re, e1.im, e1.re);
            self.scratch.get_mut(i1).ok_or(INTERNAL)?.re = a;
            self.scratch.get_mut(i0).ok_or(INTERNAL)?.im = b;
            let (a, b) = T::cmul(z0.im, z0.re, e0.im, e0.re);
            self.scratch.get_mut(i0).ok_or(INTERNAL)?.re = a;
            self.scratch.get_mut(i1).ok_or(INTERNAL)?.im = b;
        }

        for (pair, z) in dst.chunks_exact_mut(2).zip(&self.scratch) {
            let [re, im] = pair else { return Err(INTERNAL) };
            *re = z.re;
            *im = z.im;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    /// `ff_tx_mdct_naive_fwd` in double precision, on samples already converted to real values.
    fn naive_forward(src: &[f64], len: usize, scale: f64) -> Vec<f64> {
        let phase = PI / (4.0 * len as f64);
        (0..len)
            .map(|i| {
                let sum: f64 = (0..2 * len)
                    .map(|j| src[j] * (((2 * j + 1 + len) * (2 * i + 1)) as f64 * phase).cos())
                    .sum();
                sum * scale
            })
            .collect()
    }

    /// `ff_tx_mdct_naive_inv` in double precision.
    fn naive_inverse(src: &[f64], len2: usize, scale: f64) -> Vec<f64> {
        let len = len2 / 2;
        let phase = PI / (4.0 * len2 as f64);
        let mut out = vec![0.0; len2];
        for i in 0..len {
            let i_d = phase * (4 * len - 2 * i - 1) as f64;
            let i_u = phase * (3 * len2 + 2 * i + 1) as f64;
            let (mut sum_d, mut sum_u) = (0.0, 0.0);
            for (j, &val) in src.iter().enumerate().take(len2) {
                let a = (2 * j + 1) as f64;
                sum_d += (a * i_d).cos() * val;
                sum_u += (a * i_u).cos() * val;
            }
            out[i] = sum_d * scale;
            out[i + len] = -sum_u * scale;
        }
        out
    }

    /// Deterministic pseudo-random values in -1.0..1.0.
    fn noise(count: usize, seed: u64) -> Vec<f64> {
        let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (0..count)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((state >> 11) as f64 / (1_u64 << 53) as f64) * 2.0 - 1.0
            })
            .collect()
    }

    fn max_abs(values: &[f64]) -> f64 {
        values.iter().fold(0.0, |m, v| m.max(v.abs()))
    }

    /// (len, scale) pairs: the AC-3 codec's own (decoder 128 and 256 with scale 1; the float encoder's 256 with
    /// -2/512; the fixed encoder's 256 with -1) and a spread of other sizes and signs.
    const CASES: [(usize, f32); 11] = [
        (4, 1.0),
        (8, 1.0),
        (16, 1.0),
        (32, 0.5),
        (64, 1.0),
        (128, 1.0),
        (256, 1.0),
        (256, -2.0 / 512.0),
        (256, -1.0),
        (512, 1.0),
        (1024, -0.25),
    ];

    #[test]
    fn float_forward_matches_the_definition() {
        for (len, scale) in CASES {
            let input = noise(2 * len, len as u64);
            let src: Vec<f32> = input.iter().map(|&v| v as f32).collect();
            let want = naive_forward(
                &src.iter().map(|&v| f64::from(v)).collect::<Vec<_>>(),
                len,
                f64::from(scale),
            );
            let mut dst = vec![0.0_f32; len];
            Mdct::<f32>::new(len, false, scale)
                .unwrap()
                .transform(&mut dst, &src)
                .unwrap();
            let tolerance = 2e-5 * max_abs(&want).max(1.0);
            for (k, (&got, &w)) in dst.iter().zip(&want).enumerate() {
                assert!(
                    (f64::from(got) - w).abs() <= tolerance,
                    "len {len} scale {scale} bin {k}: {got} vs {w}"
                );
            }
        }
    }

    #[test]
    fn float_inverse_matches_the_definition() {
        for (len, scale) in CASES {
            let input = noise(len, 100 + len as u64);
            let src: Vec<f32> = input.iter().map(|&v| v as f32).collect();
            let want = naive_inverse(
                &src.iter().map(|&v| f64::from(v)).collect::<Vec<_>>(),
                len,
                f64::from(scale),
            );
            let mut dst = vec![0.0_f32; len];
            Mdct::<f32>::new(len, true, scale)
                .unwrap()
                .transform(&mut dst, &src)
                .unwrap();
            let tolerance = 2e-5 * max_abs(&want).max(1.0);
            for (k, (&got, &w)) in dst.iter().zip(&want).enumerate() {
                assert!(
                    (f64::from(got) - w).abs() <= tolerance,
                    "len {len} scale {scale} sample {k}: {got} vs {w}"
                );
            }
        }
    }

    /// The integer transform works on 31-bit fixed point: a value v stands for v / 2^31.
    const Q31: f64 = 2_147_483_648.0;

    #[test]
    fn int32_forward_matches_the_definition() {
        for (len, scale) in CASES {
            // inputs up to 2^20 / 2^31, as small PCM scaled for the fixed-point encoder: the sums stay in range
            let input = noise(2 * len, 200 + len as u64);
            let src: Vec<i32> = input.iter().map(|&v| (v * f64::from(1 << 20)) as i32).collect();
            let real: Vec<f64> = src.iter().map(|&v| f64::from(v) / Q31).collect();
            // the transform folds with a 6 bit shift: the same scaling as FOLD, applied here for the comparison
            let want: Vec<f64> = naive_forward(&real, len, f64::from(scale))
                .iter()
                .map(|v| v * Q31)
                .collect();
            let mut dst = vec![0_i32; len];
            Mdct::<i32>::new(len, false, scale)
                .unwrap()
                .transform(&mut dst, &src)
                .unwrap();
            // FOLD divides by 64, so the real transform of the folded input is 1/64 of the definition's
            let tolerance = 3e-5 * max_abs(&want).max(1.0) / 64.0 + 16.0;
            let mut worst = 0.0_f64;
            for (k, (&got, &w)) in dst.iter().zip(&want).enumerate() {
                let w = w / 64.0;
                worst = worst.max((f64::from(got) - w).abs());
                assert!(
                    (f64::from(got) - w).abs() <= tolerance,
                    "len {len} scale {scale} bin {k}: {got} vs {w}"
                );
            }
            assert!(worst.is_finite());
        }
    }

    #[test]
    fn int32_inverse_matches_the_definition() {
        for (len, scale) in CASES {
            let input = noise(len, 300 + len as u64);
            let src: Vec<i32> = input.iter().map(|&v| (v * f64::from(1 << 24)) as i32).collect();
            let real: Vec<f64> = src.iter().map(|&v| f64::from(v) / Q31).collect();
            let want: Vec<f64> = naive_inverse(&real, len, f64::from(scale))
                .iter()
                .map(|v| v * Q31)
                .collect();
            let mut dst = vec![0_i32; len];
            Mdct::<i32>::new(len, true, scale)
                .unwrap()
                .transform(&mut dst, &src)
                .unwrap();
            let tolerance = 3e-5 * max_abs(&want).max(1.0) + 16.0;
            for (k, (&got, &w)) in dst.iter().zip(&want).enumerate() {
                assert!(
                    (f64::from(got) - w).abs() <= tolerance,
                    "len {len} scale {scale} sample {k}: {got} vs {w}"
                );
            }
        }
    }

    #[test]
    fn transforms_are_deterministic_and_reusable() {
        let src: Vec<f32> = noise(512, 7).iter().map(|&v| v as f32).collect();
        let mut t = Mdct::<f32>::new(256, false, -1.0).unwrap();
        let (mut a, mut b) = (vec![0.0; 256], vec![0.0; 256]);
        t.transform(&mut a, &src).unwrap();
        t.transform(&mut b, &src).unwrap();
        assert_eq!(a, b);
        assert_eq!(t.coefficients(), 256);
    }

    #[test]
    fn integer_twiddles_follow_rescale() {
        // RESCALE rounds the product to single precision first: 2^31 * cos(pi/4) as f32 is not the nearest integer
        let exact = (std::f64::consts::FRAC_1_SQRT_2 * Q31).round() as i64;
        let got = i64::from(<i32 as Sample>::rescale(std::f64::consts::FRAC_1_SQRT_2));
        assert!((got - exact).abs() <= 64, "within one float ulp of the exact value");
        assert_eq!(<i32 as Sample>::rescale(1.0), i32::MAX, "1.0 clips to INT32_MAX");
        assert_eq!(<i32 as Sample>::rescale(-1.0), i32::MIN);
        assert_eq!(<i32 as Sample>::rescale(0.0), 0);
    }

    #[test]
    fn integer_arithmetic_wraps_and_rounds_like_c() {
        assert_eq!(<i32 as Sample>::fold(100, 28), (100 + 28 + 32) >> 6);
        assert_eq!(<i32 as Sample>::fold(-100, 28), (-100_i32 + 28 + 32) >> 6);
        assert_eq!(<i32 as Sample>::fold(i32::MAX, 1), i32::MIN.wrapping_add(32) >> 6);
        // CMUL rounds to nearest: (1/2) * (1/2) in Q31 is 1/4
        let half = 1 << 30;
        assert_eq!(<i32 as Sample>::cmul(half, 0, half, 0), (1 << 29, 0));
        assert_eq!(<i32 as Sample>::cmul(0, half, 0, half), (-(1 << 29), 0));
        assert_eq!(<i32 as Sample>::neg(i32::MIN), i32::MIN);
    }

    #[test]
    fn split_radix_permutation_is_a_permutation() {
        for len in [4, 8, 16, 64, 128] {
            for inverse in [false, true] {
                let mut seen = vec![false; len];
                for i in 0..len {
                    let target = revtab_entry(i, len, inverse);
                    assert!(!seen[target], "len {len} inverse {inverse}: {target} twice");
                    seen[target] = true;
                }
            }
        }
    }

    #[test]
    fn construction_and_run_refuse_what_does_not_fit() {
        assert!(Mdct::<f32>::new(0, false, 1.0).is_err());
        assert!(Mdct::<f32>::new(3, false, 1.0).is_err());
        assert!(Mdct::<f32>::new(2, false, 1.0).is_err());
        assert!(Mdct::<f32>::new(100, false, 1.0).is_err());
        assert!(Mdct::<f32>::new(MAX_MDCT_LEN * 2, false, 1.0).is_err());
        let mut fwd = Mdct::<i32>::new(64, false, 1.0).unwrap();
        assert!(
            fwd.transform(&mut [0; 64], &[0; 64]).is_err(),
            "forward needs 2 * len inputs"
        );
        assert!(fwd.transform(&mut [0; 63], &[0; 128]).is_err());
        let mut inv = Mdct::<i32>::new(64, true, 1.0).unwrap();
        assert!(
            inv.transform(&mut [0; 64], &[0; 128]).is_err(),
            "inverse needs len inputs"
        );
        assert!(inv.transform(&mut [0; 64], &[0; 64]).is_ok());
    }

    proptest::proptest! {
        #[test]
        fn random_integer_input_never_panics(
            src in proptest::collection::vec(proptest::num::i32::ANY, 128),
            scale in -4.0_f32..4.0,
        ) {
            let mut dst = vec![0_i32; 64];
            Mdct::<i32>::new(64, false, scale).unwrap().transform(&mut dst, &src).unwrap();
            let mut out = vec![0_i32; 64];
            Mdct::<i32>::new(64, true, scale).unwrap().transform(&mut out, &src[..64]).unwrap();
        }
    }
}
