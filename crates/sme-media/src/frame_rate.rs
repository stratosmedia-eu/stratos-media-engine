// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: ported to Rust with checked 128-bit arithmetic, 2026-10-23.
// Derived from: ffmpeg/libavutil/rational.c @ 1041abdc962f

//! Frame rates as the reference demuxers state them (`r_frame_rate` and `avg_frame_rate` of ffprobe), computed from what the
//! container holds, and the rational reduction they go through ([`reduce`], the continued-fraction method of libavutil's
//! `av_reduce`). A rate is `Some` only where the demuxer states it itself; the guesses `avformat_find_stream_info` makes
//! from packet timestamps (a variable-rate MP4, a fragmented MP4's `r_frame_rate`) are not reproduced, so those streams
//! give `None` and the `sme` program leaves such a file to the real ffprobe.

use crate::probe::Rational;

/// `INT_MAX`, the bound FFmpeg's MP4 demuxer reduces frame rates to.
pub const MP4_MAX: u64 = 2_147_483_647;
/// The bound of the Matroska demuxer.
const MATROSKA_MAX: u64 = 30_000;

/// The best approximation `n/d` of `num/den` with both parts at most `max` (the reduced fraction itself when it fits).
/// A zero denominator reduces as in libavutil: `num/0` gives `1/0` for a non-zero `num` and `0/0` for 0.
pub fn reduce(num: u64, den: u64, max: u64) -> Rational {
    let mut num = u128::from(num);
    let mut den = u128::from(den);
    let max = u128::from(max);
    let gcd = {
        let (mut a, mut b) = (num, den);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    if gcd > 1 {
        num /= gcd;
        den /= gcd;
    }
    let (mut a0, mut a1) = ((0u128, 1u128), (1u128, 0u128));
    if num <= max && den <= max {
        a1 = (num, den);
        den = 0;
    }
    while den != 0 {
        let x = num / den;
        let next_den = num - den * x;
        let (a2n, a2d) = (x * a1.0 + a0.0, x * a1.1 + a0.1);
        if a2n > max || a2d > max {
            let mut x = x;
            if let Some(limit) = (max - a0.0).checked_div(a1.0) {
                x = limit;
            }
            if let Some(limit) = (max - a0.1).checked_div(a1.1) {
                x = x.min(limit);
            }
            if den * (2 * x * a1.1 + a0.1) > num * a1.1 {
                a1 = (x * a1.0 + a0.0, x * a1.1 + a0.1);
            }
            break;
        }
        a0 = a1;
        a1 = (a2n, a2d);
        num = den;
        den = next_den;
    }
    Rational {
        num: u64::try_from(a1.0).unwrap_or(u64::MAX),
        den: u64::try_from(a1.1).unwrap_or(u64::MAX),
    }
}

/// MP4: `avg_frame_rate` of a video track, `time scale × samples / total duration` over the whole `stts` (or every `trun`
/// sample), reduced to `i32` range; `None` without samples or duration.
pub fn mp4_average(time_scale: u32, samples: u64, duration: u64) -> Option<Rational> {
    if samples == 0 || duration == 0 {
        return None;
    }
    let numerator = u128::from(time_scale).checked_mul(u128::from(samples))?;
    Some(reduce(u64::try_from(numerator).ok()?, duration, MP4_MAX))
}

/// MP4: `r_frame_rate` of a video track whose `stts` has a constant sample duration (every run but the last has the first
/// run's duration, as the demuxer tests it): `time scale / duration`. `None` for a varying duration or no `stts`.
pub fn mp4_real(time_scale: u32, runs: &[(u32, u32)]) -> Option<Rational> {
    let (_, first) = *runs.first()?;
    if first == 0 {
        return None;
    }
    let inner = runs.get(1..runs.len().saturating_sub(1)).unwrap_or_default();
    inner
        .iter()
        .all(|&(_, duration)| duration == first)
        .then(|| reduce(u64::from(time_scale), u64::from(first), MP4_MAX))
}

/// Matroska: `avg_frame_rate` from `DefaultDuration` (nanoseconds per frame), and `r_frame_rate` equal to it when it is
/// between 5 and 1000 frames per second (exclusive); the demuxer states nothing else.
pub fn matroska(default_duration_ns: u64) -> Option<(Rational, Option<Rational>)> {
    if default_duration_ns == 0 {
        return None;
    }
    // The demuxer halves both parts when the duration does not fit a signed 64-bit value.
    let half = if default_duration_ns > i64::MAX as u64 { 2 } else { 1 };
    let average = reduce(1_000_000_000 / half, default_duration_ns / half, MATROSKA_MAX);
    let real = (average.num < average.den.saturating_mul(1000) && average.num > average.den.saturating_mul(5))
        .then_some(average);
    Some((average, real))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(num: u64, den: u64) -> Rational {
        Rational { num, den }
    }

    #[test]
    fn reduce_exact_and_approximated_fractions() {
        assert_eq!(reduce(10240, 1024, MP4_MAX), r(10, 1));
        assert_eq!(reduce(2 * 10240, 3359, MP4_MAX), r(20480, 3359));
        assert_eq!(reduce(30000, 1001, MP4_MAX), r(30000, 1001));
        assert_eq!(reduce(0, 5, 100), r(0, 1));
        // 1e9 / 41708333 ns is 23.97602...; with parts at most 30000 the closest fraction is 24000/1001.
        assert_eq!(reduce(1_000_000_000, 41_708_333, MATROSKA_MAX), r(24000, 1001));
        // A fraction whose reduced parts exceed the bound is approximated, never beyond it.
        let approx = reduce(1_234_567, 7_654_321, 1000);
        assert!(approx.num <= 1000 && approx.den <= 1000);
        assert!((approx.num as f64 / approx.den as f64 - 1_234_567.0 / 7_654_321.0).abs() < 1e-3);
        assert_eq!(reduce(5, 0, 100), r(1, 0));
        assert_eq!(reduce(0, 0, 100), r(0, 0));
    }

    #[test]
    fn mp4_average_is_samples_per_duration_in_the_time_scale() {
        assert_eq!(mp4_average(10240, 2, 2048), Some(r(10, 1)));
        assert_eq!(mp4_average(10240, 2, 3359), Some(r(20480, 3359)));
        assert_eq!(mp4_average(10240, 0, 2048), None);
        assert_eq!(mp4_average(10240, 2, 0), None);
    }

    #[test]
    fn mp4_real_needs_a_constant_duration_except_in_the_last_run() {
        assert_eq!(mp4_real(10240, &[(2, 1024)]), Some(r(10, 1)));
        assert_eq!(mp4_real(30000, &[(100, 1001), (1, 500)]), Some(r(30000, 1001)));
        assert_eq!(mp4_real(30000, &[(100, 1001), (50, 1002), (1, 1001)]), None);
        assert_eq!(mp4_real(30000, &[]), None);
        assert_eq!(mp4_real(30000, &[(5, 0)]), None);
    }

    #[test]
    fn matroska_rates_come_from_the_default_duration() {
        assert_eq!(matroska(100_000_000), Some((r(10, 1), Some(r(10, 1)))));
        assert_eq!(matroska(41_708_333), Some((r(24000, 1001), Some(r(24000, 1001)))));
        // 2 fps and 2000 fps are outside the (5, 1000) window: average only.
        assert_eq!(matroska(500_000_000), Some((r(2, 1), None)));
        assert_eq!(matroska(500_000), Some((r(2000, 1), None)));
        assert_eq!(matroska(0), None);
    }
}
