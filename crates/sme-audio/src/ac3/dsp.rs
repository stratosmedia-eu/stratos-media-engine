// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2011 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: ported to Rust (plain loops, the C bodies only), 2026-10-30.
// Derived from: ffmpeg/libavcodec/ac3dsp.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3dsp.h @ 1041abdc962f
//! The AC-3 digital signal processing helpers of `libavcodec/ac3dsp.c`, as plain Rust. FFmpeg also ships x86 and AArch64
//! assembly versions; SIMD here waits for a benchmark (E-08). Slices replace pointer plus length: every function
//! checks that its slices are long enough and says so with [`Ac3Error`] instead of reading past the end.

use super::Ac3Error;
use super::defs::{AC3_MAX_BLOCKS, AC3_MAX_COEFS, EAC3_MAX_CHANNELS};
use super::tab::{BAND_START_TAB, BIN_TO_BAND_TAB};
use std::ops::Range;

/// Number of mantissa bits written for each bap value; baps with fractional bits are 0 and calculated separately
/// (`ff_ac3_bap_bits`).
pub const BAP_BITS: [u16; 16] = [0, 0, 0, 3, 0, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 16];

/// Stride between the exponents of consecutive blocks in a frame's exponent array.
const BLOCK_STRIDE: usize = 256;
/// The SNR offset that makes every bit allocation pointer zero.
const SNR_OFFSET_ALL_ZERO: i32 = -960;

const SHORT_BUFFER: Ac3Error = Ac3Error::new("buffer shorter than the requested length");
const BAD_RANGE: Ac3Error = Ac3Error::new("bin range outside the bit allocation tables");
const BAD_CHANNELS: Ac3Error = Ac3Error::new("channel count or matrix does not fit");

/// Sets each exponent in a block to the minimum of itself and the exponents in the same bin of up to 5 following
/// blocks (`ac3_exponent_min`); `exp` holds the blocks 256 entries apart.
///
/// # Errors
/// If `num_reuse_blocks` is above 5 or `exp` is shorter than `256 * num_reuse_blocks + nb_coefs`.
pub fn exponent_min(exp: &mut [u8], num_reuse_blocks: usize, nb_coefs: usize) -> Result<(), Ac3Error> {
    if num_reuse_blocks == 0 {
        return Ok(());
    }
    if num_reuse_blocks >= AC3_MAX_BLOCKS || nb_coefs > BLOCK_STRIDE {
        return Err(SHORT_BUFFER);
    }
    if exp.len() < BLOCK_STRIDE * num_reuse_blocks + nb_coefs {
        return Err(SHORT_BUFFER);
    }
    for i in 0..nb_coefs {
        let mut min_exp = *exp.get(i).ok_or(SHORT_BUFFER)?;
        for blk in 1..=num_reuse_blocks {
            let next = *exp.get(i + BLOCK_STRIDE * blk).ok_or(SHORT_BUFFER)?;
            min_exp = min_exp.min(next);
        }
        *exp.get_mut(i).ok_or(SHORT_BUFFER)? = min_exp;
    }
    Ok(())
}

/// Converts floats in [-1.0, 1.0] to int32 in [-(1<<24), 1<<24], rounding to nearest even (`float_to_fixed24`,
/// `lrintf`); the conversion goes through a 64-bit integer and keeps its low 32 bits like the C assignment.
///
/// # Errors
/// If the slices differ in length or the length is not a multiple of 8 (the C code works in groups of eight).
pub fn float_to_fixed24(dst: &mut [i32], src: &[f32]) -> Result<(), Ac3Error> {
    if dst.len() != src.len() || src.len() % 8 != 0 {
        return Err(SHORT_BUFFER);
    }
    const SCALE: f32 = (1 << 24) as f32;
    for (d, &s) in dst.iter_mut().zip(src) {
        *d = (s * SCALE).round_ties_even() as i64 as i32;
    }
    Ok(())
}

/// Calculates the bit allocation pointers `bap[bins]` from the masking curve and the power spectral density
/// (`ac3_bit_alloc_calc_bap`). `snr_offset == -960` zeroes the first 256 pointers.
///
/// # Errors
/// If the range is empty or above bin 253, or a slice is too short (`mask` 50 entries, `psd` and `bap` 256).
pub fn bit_alloc_calc_bap(
    mask: &[i16],
    psd: &[i16],
    bins: Range<usize>,
    snr_offset: i32,
    floor: i32,
    bap_tab: &[u8; 64],
    bap: &mut [u8],
) -> Result<(), Ac3Error> {
    let Range { start, end } = bins;
    if bap.len() < AC3_MAX_COEFS {
        return Err(SHORT_BUFFER);
    }
    // special case, if snr offset is -960, set all bap's to zero
    if snr_offset == SNR_OFFSET_ALL_ZERO {
        bap.iter_mut().take(AC3_MAX_COEFS).for_each(|b| *b = 0);
        return Ok(());
    }
    if start >= end || end > BIN_TO_BAND_TAB.len() || psd.len() < end {
        return Err(BAD_RANGE);
    }

    let mut bin = start;
    let mut band = usize::from(*BIN_TO_BAND_TAB.get(start).ok_or(BAD_RANGE)?);
    loop {
        let m = ((i32::from(*mask.get(band).ok_or(SHORT_BUFFER)?) - snr_offset - floor).max(0) & 0x1FE0) + floor;
        band += 1;
        let band_end = usize::from(*BAND_START_TAB.get(band).ok_or(BAD_RANGE)?).min(end);
        while bin < band_end {
            let address = ((i32::from(*psd.get(bin).ok_or(SHORT_BUFFER)?) - m) >> 5).clamp(0, 63);
            let index = usize::try_from(address).map_err(|_| BAD_RANGE)?;
            *bap.get_mut(bin).ok_or(SHORT_BUFFER)? = *bap_tab.get(index).ok_or(BAD_RANGE)?;
            bin += 1;
        }
        if end <= band_end {
            return Ok(());
        }
    }
}

/// Adds the counts of each bap value in `bap` to `mant_cnt` (`ac3_update_bap_counts`).
///
/// # Errors
/// If a bap value is 16 or more.
pub fn update_bap_counts(mant_cnt: &mut [u16; 16], bap: &[u8]) -> Result<(), Ac3Error> {
    for &b in bap.iter().rev() {
        let slot = mant_cnt
            .get_mut(usize::from(b))
            .ok_or(Ac3Error::new("bit allocation pointer above 15"))?;
        *slot = slot.wrapping_add(1);
    }
    Ok(())
}

/// Number of bits needed to encode the mantissas whose bap counts are in `mant_cnt`, one row per block
/// (`ac3_compute_mantissa_size`).
pub fn compute_mantissa_size(mant_cnt: &[[u16; 16]; AC3_MAX_BLOCKS]) -> i32 {
    let mut bits = 0_i32;
    for blk in mant_cnt {
        let cnt = |bap: usize| blk.get(bap).copied().map_or(0, i32::from);
        // bap=1 : 3 mantissas in 5 bits
        bits += (cnt(1) / 3) * 5;
        // bap=2 : 3 mantissas in 7 bits
        // bap=4 : 2 mantissas in 7 bits
        bits += ((cnt(2) / 3) + (cnt(4) >> 1)) * 7;
        // bap=3 : 1 mantissa in 3 bits
        bits += cnt(3) * 3;
        // bap=5 to 15 : get bits per mantissa from table
        for bap in 5..16 {
            bits += cnt(bap) * BAP_BITS.get(bap).copied().map_or(0, i32::from);
        }
    }
    bits
}

/// Extracts the exponent of each coefficient: `23 - floor(log2(|c|))`, 24 for zero (`ac3_extract_exponents`). The
/// most negative coefficient wraps to 248 like the C `uint8_t` store.
///
/// # Errors
/// If a slice is shorter than `nb_coefs`.
pub fn extract_exponents(exp: &mut [u8], coef: &[i32], nb_coefs: usize) -> Result<(), Ac3Error> {
    if exp.len() < nb_coefs || coef.len() < nb_coefs {
        return Err(SHORT_BUFFER);
    }
    for (e, &c) in exp.iter_mut().zip(coef).take(nb_coefs) {
        let v = c.unsigned_abs();
        *e = if v == 0 {
            24
        } else {
            (23 - i32::try_from(v.ilog2()).unwrap_or(31)) as u8
        };
    }
    Ok(())
}

/// Sums of squares of left, right, mid (l+r) and side (l-r) over `len` coefficient pairs
/// (`ac3_sum_square_butterfly_int32`); the mid and side sums use wrapping 32-bit adds like the C `int`.
///
/// # Errors
/// If a slice is shorter than `len`.
pub fn sum_square_butterfly_int32(coef0: &[i32], coef1: &[i32], len: usize) -> Result<[i64; 4], Ac3Error> {
    if coef0.len() < len || coef1.len() < len {
        return Err(SHORT_BUFFER);
    }
    let mut sum = [0_i64; 4];
    for (&lt, &rt) in coef0.iter().zip(coef1).take(len) {
        let md = lt.wrapping_add(rt);
        let sd = lt.wrapping_sub(rt);
        sum[0] = sum[0].wrapping_add(i64::from(lt) * i64::from(lt));
        sum[1] = sum[1].wrapping_add(i64::from(rt) * i64::from(rt));
        sum[2] = sum[2].wrapping_add(i64::from(md) * i64::from(md));
        sum[3] = sum[3].wrapping_add(i64::from(sd) * i64::from(sd));
    }
    Ok(sum)
}

/// Float version of [`sum_square_butterfly_int32`] (`ac3_sum_square_butterfly_float`), summed in order in `f32`.
///
/// # Errors
/// If a slice is shorter than `len`.
pub fn sum_square_butterfly_float(coef0: &[f32], coef1: &[f32], len: usize) -> Result<[f32; 4], Ac3Error> {
    if coef0.len() < len || coef1.len() < len {
        return Err(SHORT_BUFFER);
    }
    let mut sum = [0.0_f32; 4];
    for (&lt, &rt) in coef0.iter().zip(coef1).take(len) {
        let md = lt + rt;
        let sd = lt - rt;
        sum[0] += lt * lt;
        sum[1] += rt * rt;
        sum[2] += md * md;
        sum[3] += sd * sd;
    }
    Ok(sum)
}

/// Which downmix routine `ff_ac3dsp_downmix` picked for the current channel counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownmixKind {
    /// Not chosen yet, or no special case applies: the generic loop.
    Generic,
    /// 5 channels to 2 with a symmetric matrix.
    FiveToTwoSymmetric,
    /// 5 channels to 1 with a symmetric matrix.
    FiveToOneSymmetric,
}

/// Downmix state (the `downmix`/`downmix_fixed`, `in_channels`, `out_channels` part of `AC3DSPContext`). Like FFmpeg
/// it chooses the special-case routine when the channel counts *change* and keeps it until they change again.
#[derive(Debug, Clone, Copy, Default)]
pub struct Downmixer {
    float_state: Option<(usize, usize, DownmixKind)>,
    fixed_state: Option<(usize, usize, DownmixKind)>,
}

/// One column of samples, one entry per channel.
type Column<T> = [T; EAC3_MAX_CHANNELS];

fn check_planes<T>(
    samples: &[&mut [T]],
    matrix_fits: bool,
    out_ch: usize,
    in_ch: usize,
    len: usize,
) -> Result<(), Ac3Error> {
    if in_ch == 0 || in_ch > EAC3_MAX_CHANNELS || !(1..=2).contains(&out_ch) || out_ch > in_ch {
        return Err(BAD_CHANNELS);
    }
    if samples.len() < in_ch || samples.iter().take(in_ch).any(|plane| plane.len() < len) {
        return Err(SHORT_BUFFER);
    }
    if !matrix_fits {
        return Err(BAD_CHANNELS);
    }
    Ok(())
}

fn gather<T: Copy>(samples: &[&mut [T]], i: usize, col: &mut Column<T>) {
    for (slot, plane) in col.iter_mut().zip(samples) {
        if let Some(&v) = plane.get(i) {
            *slot = v;
        }
    }
}

fn store<T: Copy>(samples: &mut [&mut [T]], channel: usize, i: usize, value: T) {
    if let Some(slot) = samples.get_mut(channel).and_then(|plane| plane.get_mut(i)) {
        *slot = value;
    }
}

fn at<T: Copy + Default>(values: &[T], index: usize) -> T {
    values.get(index).copied().unwrap_or_default()
}

fn mx<T: Copy + Default>(matrix: &[&[T]], row: usize, col: usize) -> T {
    matrix.get(row).map_or_else(T::default, |r| at(r, col))
}

/// Float matrix test of `ff_ac3dsp_downmix`: the C code compares the raw bits of the floats as integers.
fn float_kind(in_ch: usize, out_ch: usize, matrix: &[&[f32]]) -> DownmixKind {
    let bits = |r, c| mx(matrix, r, c).to_bits();
    if in_ch == 5
        && out_ch == 2
        && bits(1, 0) | bits(0, 2) | bits(1, 3) | bits(0, 4) | (bits(0, 1) ^ bits(1, 1)) | (bits(0, 0) ^ bits(1, 2))
            == 0
    {
        DownmixKind::FiveToTwoSymmetric
    } else if in_ch == 5 && out_ch == 1 && bits(0, 0) == bits(0, 2) && bits(0, 3) == bits(0, 4) {
        DownmixKind::FiveToOneSymmetric
    } else {
        DownmixKind::Generic
    }
}

fn fixed_kind(in_ch: usize, out_ch: usize, matrix: &[&[i16]]) -> DownmixKind {
    let m = |r, c| mx(matrix, r, c);
    if in_ch == 5
        && out_ch == 2
        && m(1, 0) | m(0, 2) | m(1, 3) | m(0, 4) | (m(0, 1) ^ m(1, 1)) | (m(0, 0) ^ m(1, 2)) == 0
    {
        DownmixKind::FiveToTwoSymmetric
    } else if in_ch == 5 && out_ch == 1 && m(0, 0) == m(0, 2) && m(0, 3) == m(0, 4) {
        DownmixKind::FiveToOneSymmetric
    } else {
        DownmixKind::Generic
    }
}

impl Downmixer {
    /// Creates a downmixer that has not seen any channel counts yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Downmixes `len` float samples of `in_ch` planes to `out_ch` (1 or 2) planes in place; `matrix[out][in]`
    /// (`ff_ac3dsp_downmix`).
    ///
    /// # Errors
    /// If the channel counts, planes or matrix do not fit.
    pub fn downmix(
        &mut self,
        samples: &mut [&mut [f32]],
        matrix: &[&[f32]],
        out_ch: usize,
        in_ch: usize,
        len: usize,
    ) -> Result<(), Ac3Error> {
        check_planes(
            samples,
            matrix.len() >= out_ch && matrix.iter().take(out_ch).all(|row| row.len() >= in_ch),
            out_ch,
            in_ch,
            len,
        )?;
        let kind = match self.float_state {
            Some((i, o, kind)) if i == in_ch && o == out_ch => kind,
            _ => {
                let kind = float_kind(in_ch, out_ch, matrix);
                self.float_state = Some((in_ch, out_ch, kind));
                kind
            }
        };
        let front = mx(matrix, 0, 0);
        let center = mx(matrix, 0, 1);
        let surround = mx(matrix, 0, 3);
        let mut col: Column<f32> = [0.0; EAC3_MAX_CHANNELS];
        for i in 0..len {
            gather(samples, i, &mut col);
            let s = |j: usize| at(&col, j);
            match kind {
                DownmixKind::FiveToTwoSymmetric => {
                    let v0 = s(0) * front + s(1) * center + s(3) * surround;
                    let v1 = s(1) * center + s(2) * front + s(4) * surround;
                    store(samples, 0, i, v0);
                    store(samples, 1, i, v1);
                }
                DownmixKind::FiveToOneSymmetric => {
                    let v = s(0) * front + s(1) * center + s(2) * front + s(3) * surround + s(4) * surround;
                    store(samples, 0, i, v);
                }
                DownmixKind::Generic => {
                    let mut v0 = 0.0_f32;
                    let mut v1 = 0.0_f32;
                    for j in 0..in_ch {
                        v0 += s(j) * mx(matrix, 0, j);
                        if out_ch == 2 {
                            v1 += s(j) * mx(matrix, 1, j);
                        }
                    }
                    store(samples, 0, i, v0);
                    if out_ch == 2 {
                        store(samples, 1, i, v1);
                    }
                }
            }
        }
        Ok(())
    }

    /// Fixed-point version of [`Downmixer::downmix`] with Q12 coefficients: 64-bit sums rounded by `(v + 2048) >> 12`
    /// (`ff_ac3dsp_downmix_fixed`).
    ///
    /// # Errors
    /// If the channel counts, planes or matrix do not fit.
    pub fn downmix_fixed(
        &mut self,
        samples: &mut [&mut [i32]],
        matrix: &[&[i16]],
        out_ch: usize,
        in_ch: usize,
        len: usize,
    ) -> Result<(), Ac3Error> {
        check_planes(
            samples,
            matrix.len() >= out_ch && matrix.iter().take(out_ch).all(|row| row.len() >= in_ch),
            out_ch,
            in_ch,
            len,
        )?;
        let kind = match self.fixed_state {
            Some((i, o, kind)) if i == in_ch && o == out_ch => kind,
            _ => {
                let kind = fixed_kind(in_ch, out_ch, matrix);
                self.fixed_state = Some((in_ch, out_ch, kind));
                kind
            }
        };
        let front = i64::from(mx(matrix, 0, 0));
        let center = i64::from(mx(matrix, 0, 1));
        let surround = i64::from(mx(matrix, 0, 3));
        let round = |v: i64| ((v + 2048) >> 12) as i32;
        let mut col: Column<i32> = [0; EAC3_MAX_CHANNELS];
        for i in 0..len {
            gather(samples, i, &mut col);
            let s = |j: usize| i64::from(at(&col, j));
            match kind {
                DownmixKind::FiveToTwoSymmetric => {
                    let v0 = s(0) * front + s(1) * center + s(3) * surround;
                    let v1 = s(1) * center + s(2) * front + s(4) * surround;
                    store(samples, 0, i, round(v0));
                    store(samples, 1, i, round(v1));
                }
                DownmixKind::FiveToOneSymmetric => {
                    let v = s(0) * front + s(1) * center + s(2) * front + s(3) * surround + s(4) * surround;
                    store(samples, 0, i, round(v));
                }
                DownmixKind::Generic => {
                    let mut v0 = 0_i64;
                    let mut v1 = 0_i64;
                    for j in 0..in_ch {
                        v0 += s(j) * i64::from(mx(matrix, 0, j));
                        if out_ch == 2 {
                            v1 += s(j) * i64::from(mx(matrix, 1, j));
                        }
                    }
                    store(samples, 0, i, round(v0));
                    if out_ch == 2 {
                        store(samples, 1, i, round(v1));
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ac3::tab::BAP_TAB;

    #[test]
    fn exponent_min_takes_the_minimum_over_the_reusing_blocks() {
        let mut exp = vec![9_u8; 256 * 3 + 4];
        exp[1] = 12;
        exp[256 + 1] = 7;
        exp[512 + 1] = 8;
        exp[768 + 1] = 2; // block 3 does not reuse the exponents of block 0 when num_reuse_blocks is 2
        exponent_min(&mut exp, 2, 4).unwrap();
        assert_eq!(exp[0..4], [9, 7, 9, 9]);
        let mut again = exp.clone();
        exponent_min(&mut again, 0, 4).unwrap();
        assert_eq!(again, exp, "no reuse blocks is a no-op");
        assert!(
            exponent_min(&mut vec![0; 256 * 2 + 4], 3, 4).is_err(),
            "buffer too short for three reusing blocks"
        );
        assert!(exponent_min(&mut exp, 6, 4).is_err());
    }

    #[test]
    fn float_to_fixed24_rounds_to_nearest_even() {
        let src = [
            0.0,
            1.0,
            -1.0,
            0.5,
            2.5 / (1 << 24) as f32,
            3.5 / (1 << 24) as f32,
            -2.5 / (1 << 24) as f32,
            1.0e-9,
        ];
        let mut dst = [0_i32; 8];
        float_to_fixed24(&mut dst, &src).unwrap();
        assert_eq!(dst, [0, 1 << 24, -(1 << 24), 1 << 23, 2, 4, -2, 0]);
        assert!(float_to_fixed24(&mut dst, &src[..4]).is_err());
        assert!(float_to_fixed24(&mut dst[..7], &src[..7]).is_err());
    }

    #[test]
    fn bit_alloc_calc_bap_maps_psd_through_the_bap_table() {
        // one bin per band at the low end: mask 100 per band, snr offset 0, floor 0 => m = (100 & 0x1fe0) = 96
        let mask = [100_i16; 50];
        let mut psd = [0_i16; 256];
        psd[0] = 96; // address 0
        psd[1] = 96 + 32 * 6; // address 6 => bap 2
        psd[2] = 96 + 32 * 63; // address 63 => bap 15
        psd[3] = 96 + 32 * 1000; // clipped to 63
        psd[4] = 0; // negative: clipped to 0
        let mut bap = [9_u8; 256];
        bit_alloc_calc_bap(&mask, &psd, 0..5, 0, 0, &BAP_TAB, &mut bap).unwrap();
        assert_eq!(bap[..6], [BAP_TAB[0], BAP_TAB[6], 15, 15, 0, 9]);
        // the special offset zeroes everything
        bit_alloc_calc_bap(&mask, &psd, 0..5, -960, 0, &BAP_TAB, &mut bap).unwrap();
        assert!(bap.iter().all(|&b| b == 0));
        assert!(bit_alloc_calc_bap(&mask, &psd, 3..3, 0, 0, &BAP_TAB, &mut bap).is_err());
        assert!(bit_alloc_calc_bap(&mask, &psd, 0..254, 0, 0, &BAP_TAB, &mut bap).is_err());
        assert!(bit_alloc_calc_bap(&mask, &psd, 0..5, 0, 0, &BAP_TAB, &mut bap[..100]).is_err());
    }

    #[test]
    fn bap_counts_and_mantissa_size() {
        let mut cnt = [0_u16; 16];
        update_bap_counts(&mut cnt, &[1, 1, 1, 2, 2, 2, 4, 4, 3, 5, 15, 15]).unwrap();
        assert_eq!(cnt[1..6], [3, 3, 1, 2, 1]);
        assert_eq!(cnt[15], 2);
        assert!(update_bap_counts(&mut cnt, &[16]).is_err());
        let mut blocks = [[0_u16; 16]; AC3_MAX_BLOCKS];
        blocks[0] = cnt;
        // bap1: 3/3*5 = 5; bap2: (3/3 + 2/2)*7 = 14; bap3: 1*3 = 3; bap5: 1*4... table gives 4 bits for bap 5
        let expected = 5 + (1 + 1) * 7 + 3 + 4 + 2 * 16;
        assert_eq!(compute_mantissa_size(&blocks), expected);
    }

    #[test]
    fn exponents_are_23_minus_log2() {
        let coef = [0, 1, -1, 2, 255, 256, 1 << 23, i32::MAX, i32::MIN];
        let mut exp = [0_u8; 9];
        extract_exponents(&mut exp, &coef, 9).unwrap();
        assert_eq!(exp, [24, 23, 23, 22, 16, 15, 0, (23 - 30) as u8, (23_i32 - 31) as u8]);
        assert!(extract_exponents(&mut exp, &coef, 10).is_err());
    }

    #[test]
    fn butterfly_sums() {
        let a = [3, -4, 5, 0];
        let b = [1, 2, -5, 7];
        let sums = sum_square_butterfly_int32(&a, &b, 4).unwrap();
        // lt^2 = 50, rt^2 = 79, md = [4,-2,0,7] => 69, sd = [2,-6,10,-7] => 189
        assert_eq!(sums, [50, 79, 69, 189]);
        let fa = a.map(|v| v as f32);
        let fb = b.map(|v| v as f32);
        assert_eq!(
            sum_square_butterfly_float(&fa, &fb, 4).unwrap(),
            [50.0, 79.0, 69.0, 189.0]
        );
        assert!(sum_square_butterfly_int32(&a, &b[..3], 4).is_err());
        assert!(sum_square_butterfly_float(&fa[..2], &fb, 4).is_err());
        // wraps like the C int for mid and side
        let big = sum_square_butterfly_int32(&[i32::MAX], &[i32::MAX], 1).unwrap();
        assert_eq!(big[2], i64::from(-2_i32) * i64::from(-2_i32));
    }

    fn planes<T: Copy>(rows: &mut [Vec<T>]) -> Vec<&mut [T]> {
        rows.iter_mut().map(Vec::as_mut_slice).collect()
    }

    #[test]
    fn float_downmix_generic_and_symmetric_agree_with_the_formula() {
        // 5 -> 2 with a symmetric matrix: front 0.5, center 0.25, surround 0.125
        let m0 = [0.5, 0.25, 0.0, 0.125, 0.0];
        let m1 = [0.0, 0.25, 0.5, 0.0, 0.125];
        let matrix: [&[f32]; 2] = [&m0, &m1];
        let mut rows: Vec<Vec<f32>> = (0..5).map(|c| (0..4).map(|i| (c * 10 + i) as f32).collect()).collect();
        let before = rows.clone();
        let mut d = Downmixer::new();
        d.downmix(&mut planes(&mut rows), &matrix, 2, 5, 4).unwrap();
        for i in 0..4 {
            let s = |c: usize| before[c][i];
            assert_eq!(rows[0][i], s(0) * 0.5 + s(1) * 0.25 + s(3) * 0.125);
            assert_eq!(rows[1][i], s(1) * 0.25 + s(2) * 0.5 + s(4) * 0.125);
            assert_eq!(rows[2][i], before[2][i], "untouched planes stay");
        }
        // a non-symmetric matrix takes the generic path
        let g0 = [0.5, 0.25, 0.1, 0.125, 0.0];
        let g1 = [0.3, 0.25, 0.5, 0.0, 0.125];
        let mut rows: Vec<Vec<f32>> = before.clone();
        Downmixer::new()
            .downmix(&mut planes(&mut rows), &[&g0, &g1], 2, 5, 4)
            .unwrap();
        for i in 0..4 {
            let sum = |m: &[f32; 5]| (0..5).fold(0.0_f32, |a, c| a + before[c][i] * m[c]);
            assert_eq!(rows[0][i], sum(&g0));
            assert_eq!(rows[1][i], sum(&g1));
        }
        // 5 -> 1 symmetric
        let mono = [0.5, 0.25, 0.5, 0.125, 0.125];
        let mut rows = before.clone();
        Downmixer::new()
            .downmix(&mut planes(&mut rows), &[&mono], 1, 5, 4)
            .unwrap();
        for i in 0..4 {
            let s = |c: usize| before[c][i];
            assert_eq!(
                rows[0][i],
                s(0) * 0.5 + s(1) * 0.25 + s(2) * 0.5 + s(3) * 0.125 + s(4) * 0.125
            );
        }
    }

    #[test]
    fn fixed_downmix_rounds_q12_products() {
        let m0 = [2896_i16, 2048, 0, 1448, 0];
        let m1 = [0_i16, 2048, 2896, 0, 1448];
        let before: Vec<Vec<i32>> = (0..5)
            .map(|c| (0..4).map(|i| (c * 1000 + i * 77) * 1024).collect())
            .collect();
        let mut rows = before.clone();
        Downmixer::new()
            .downmix_fixed(&mut planes(&mut rows), &[&m0, &m1], 2, 5, 4)
            .unwrap();
        for i in 0..4 {
            let s = |c: usize| i64::from(before[c][i]);
            let v0 = s(0) * 2896 + s(1) * 2048 + s(3) * 1448;
            let v1 = s(1) * 2048 + s(2) * 2896 + s(4) * 1448;
            assert_eq!(i64::from(rows[0][i]), (v0 + 2048) >> 12);
            assert_eq!(i64::from(rows[1][i]), (v1 + 2048) >> 12);
        }
        // generic 3 -> 1
        let g = [4096_i16, 2048, 1024];
        let mut rows = before[..3].to_vec();
        Downmixer::new()
            .downmix_fixed(&mut planes(&mut rows), &[&g], 1, 3, 4)
            .unwrap();
        for i in 0..4 {
            let v: i64 = (0..3).map(|c| i64::from(before[c][i]) * i64::from(g[c])).sum();
            assert_eq!(i64::from(rows[0][i]), (v + 2048) >> 12);
        }
    }

    #[test]
    fn downmix_keeps_the_routine_chosen_when_the_channel_counts_changed() {
        // FFmpeg picks the special case when (in, out) change and keeps it: a later non-symmetric matrix with the
        // same counts still runs the symmetric routine. Mirror that, it decides the output.
        let sym0 = [0.5, 0.25, 0.0, 0.125, 0.0];
        let sym1 = [0.0, 0.25, 0.5, 0.0, 0.125];
        let odd0 = [0.5, 0.25, 0.9, 0.125, 0.0];
        let odd1 = [0.7, 0.25, 0.5, 0.0, 0.125];
        let src: Vec<Vec<f32>> = (0..5).map(|c| vec![c as f32 + 1.0; 2]).collect();
        let mut d = Downmixer::new();
        let mut first = src.clone();
        d.downmix(&mut planes(&mut first), &[&sym0, &sym1], 2, 5, 2).unwrap();
        let mut second = src.clone();
        d.downmix(&mut planes(&mut second), &[&odd0, &odd1], 2, 5, 2).unwrap();
        // symmetric routine reads only front/center/surround of row 0: same result as the first call
        assert_eq!(first[0], second[0]);
        let mut fresh = src.clone();
        Downmixer::new()
            .downmix(&mut planes(&mut fresh), &[&odd0, &odd1], 2, 5, 2)
            .unwrap();
        assert_ne!(fresh[0], second[0]);
    }

    #[test]
    fn downmix_refuses_shapes_that_do_not_fit() {
        let m = [1.0_f32; 5];
        let mut rows: Vec<Vec<f32>> = vec![vec![0.0; 4]; 5];
        let mut d = Downmixer::new();
        assert!(
            d.downmix(&mut planes(&mut rows), &[&m, &m], 3, 5, 4).is_err(),
            "three outputs"
        );
        assert!(d.downmix(&mut planes(&mut rows), &[&m, &m], 0, 5, 4).is_err());
        assert!(
            d.downmix(&mut planes(&mut rows), &[&m, &m], 2, 6, 4).is_err(),
            "more inputs than planes"
        );
        assert!(
            d.downmix(&mut planes(&mut rows), &[&m, &m], 2, 5, 5).is_err(),
            "longer than the planes"
        );
        assert!(
            d.downmix(&mut planes(&mut rows), &[&m], 2, 5, 4).is_err(),
            "one matrix row for two outputs"
        );
        assert!(
            d.downmix(&mut planes(&mut rows), &[&m[..4], &m], 2, 5, 4).is_err(),
            "short matrix row"
        );
        assert!(d.downmix(&mut planes(&mut rows), &[&m, &m], 2, 17, 4).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_shapes_never_panic(
            out_ch in 0_usize..4,
            in_ch in 0_usize..20,
            len in 0_usize..8,
            planes_n in 0_usize..8,
            plane_len in 0_usize..8,
            rows_n in 0_usize..4,
            row_len in 0_usize..8,
        ) {
            let mut rows: Vec<Vec<f32>> = vec![vec![1.0; plane_len]; planes_n];
            let mrows: Vec<Vec<f32>> = vec![vec![0.5; row_len]; rows_n];
            let refs: Vec<&[f32]> = mrows.iter().map(Vec::as_slice).collect();
            let _ = Downmixer::new().downmix(&mut planes(&mut rows), &refs, out_ch, in_ch, len);
            let mut irows: Vec<Vec<i32>> = vec![vec![1; plane_len]; planes_n];
            let imrows: Vec<Vec<i16>> = vec![vec![7; row_len]; rows_n];
            let irefs: Vec<&[i16]> = imrows.iter().map(Vec::as_slice).collect();
            let _ = Downmixer::new().downmix_fixed(&mut planes(&mut irows), &irefs, out_ch, in_ch, len);
        }

        #[test]
        fn random_buffers_never_panic_in_the_other_helpers(
            exp in proptest::collection::vec(proptest::num::u8::ANY, 0..1600),
            coef in proptest::collection::vec(proptest::num::i32::ANY, 0..300),
            reuse in 0_usize..8,
            n in 0_usize..400,
            bap in proptest::collection::vec(proptest::num::u8::ANY, 0..300),
        ) {
            let mut e = exp.clone();
            let _ = exponent_min(&mut e, reuse, n);
            let _ = extract_exponents(&mut e, &coef, n);
            let _ = sum_square_butterfly_int32(&coef, &coef, n);
            let mut cnt = [0_u16; 16];
            let _ = update_bap_counts(&mut cnt, &bap);
            let mask = [0_i16; 50];
            let psd = [0_i16; 256];
            let mut out = [0_u8; 256];
            let _ = bit_alloc_calc_bap(&mask, &psd, reuse..n, -960 + reuse as i32, 0, &BAP_TAB, &mut out);
        }
    }
}
