// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: the real frame rate estimate ported to Rust, as `mov_read_header` runs
// it, 2026-11-06.
// Derived from: ffmpeg/libavformat/demux.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f

//! The real frame rate (`r_frame_rate`) that `avformat_find_stream_info` estimates for a video stream whose demuxer
//! states none (VID-04): an MP4/MOV track whose `stts` durations vary, such as 23.976 fps at a time scale of 16000
//! (667 and 668 ticks). `ff_rfps_add_frame` sums, for each of FFmpeg's 399 standard rates, how far every decode time
//! lies from that rate's grid; `ff_rfps_calculate` picks the rate with the smallest variance (or the time base over the
//! durations' common divisor when that divisor is coarse).
//!
//! For MP4/MOV the estimate runs while the header is read: `mov_build_index` feeds the first 99 samples' decode times
//! (`nb_index_entries < 100`) and `mov_read_header` calls `ff_rfps_calculate` (measured: the reference's debug output
//! matches 99 samples on every generated fixture tried). `avformat_find_stream_info` then leaves the rate alone, so
//! the result depends on the sample table only.
//!
//! `tb_unreliable` gates both paths. While the header is read the codec context is still empty (no codec id, tag or
//! frame rate; `avcodec_parameters_to_context` runs later in `avformat_find_stream_info`), so only its time-base test
//! counts: a time base of 1/101 s or finer, or coarser than 1/5 s.

use crate::probe::Rational;

/// `MAX_STD_TIMEBASES` of `demux.h`: 360 rates of n/12 × 1000/1001 fps, 30 more, 3 high ones and 6 exact ones.
const MAX_STD_TIMEBASES: usize = 30 * 12 + 30 + 3 + 6;

/// `INT_MAX`, the bound `av_reduce` is given.
const INT_MAX: u64 = i32::MAX as u64;

/// `get_std_framerate`: the standard rate `i` in units of 1/(12 × 1001) fps.
fn std_framerate(i: usize) -> i64 {
    // The index is below MAX_STD_TIMEBASES (399), so every conversion below is exact.
    let i = i as i64;
    if i < 30 * 12 {
        return (i + 1) * 1001;
    }
    let i = i - 30 * 12;
    if i < 30 {
        return (i + 31) * 1001 * 12;
    }
    let i = i - 30;
    match i {
        0 => 80 * 1001 * 12,
        1 => 120 * 1001 * 12,
        2 => 240 * 1001 * 12,
        3 => 24 * 1000 * 12,
        4 => 30 * 1000 * 12,
        5 => 60 * 1000 * 12,
        6 => 12 * 1000 * 12,
        7 => 15 * 1000 * 12,
        _ => 48 * 1000 * 12,
    }
}

/// `av_gcd` for the non-negative durations used here.
fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// `duration_error[j][0|1][i]` of one standard rate `i`: the sum and the sum of squares of the distance to its grid,
/// for `j` = 0 and for a grid moved by half a frame.
#[derive(Clone, Copy, Default)]
struct RateError {
    sum: [f64; 2],
    squares: [f64; 2],
}

impl RateError {
    /// The variance over `n` frames for each of the two grids.
    fn variances(&self, n: f64) -> [f64; 2] {
        let [s0, s1] = self.sum;
        let [q0, q1] = self.squares;
        [q0 / n - (s0 / n) * (s0 / n), q1 / n - (s1 / n) * (s1 / n)]
    }

    /// `duration_error[0][1][i] < 1e10`: the rate is still a candidate.
    fn alive(&self) -> bool {
        self.squares[0] < 1e10
    }
}

/// The state `FFStreamInfo` keeps for the estimate.
struct Info {
    /// One entry per standard rate, in `get_std_framerate`'s order.
    error: Box<[RateError; MAX_STD_TIMEBASES]>,
    count: i64,
    duration_sum: i64,
    duration_gcd: i64,
    last_dts: Option<i64>,
}

impl Info {
    fn new() -> Self {
        Self {
            error: Box::new([RateError::default(); MAX_STD_TIMEBASES]),
            count: 0,
            duration_sum: 0,
            duration_gcd: 0,
            last_dts: None,
        }
    }

    /// `ff_rfps_add_frame` with a decode time `ts` in a time base of `tb_num/tb_den` (absolute times: MP4 has no
    /// relative ones).
    fn add_frame(&mut self, ts: i64, tb: f64) {
        if let Some(last) = self.last_dts
            && ts > last
            && let Some(duration) = ts.checked_sub(last)
        {
            let dts = ts as f64 * tb;
            for (i, rate) in self.error.iter_mut().enumerate() {
                if rate.alive() {
                    let sdts = dts * std_framerate(i) as f64 / (1001 * 12) as f64;
                    for (half, (sum, squares)) in [0.0, 0.5].into_iter().zip(rate.sum.iter_mut().zip(&mut rate.squares))
                    {
                        // `llrint` in the default rounding mode: halves to even.
                        let ticks = (sdts + half).round_ties_even();
                        let error = sdts - ticks + half;
                        *sum += error;
                        *squares += error * error;
                    }
                }
            }
            if self.duration_sum <= i64::MAX - duration {
                self.count += 1;
                self.duration_sum += duration;
            }
            if self.count % 10 == 0 {
                let n = self.count as f64;
                for rate in self.error.iter_mut() {
                    if rate.alive() && rate.variances(n).iter().all(|&v| v > 0.04) {
                        rate.squares = [2e10; 2];
                    }
                }
            }
            // The first values might carry some jitter.
            if self.count > 3 {
                self.duration_gcd = gcd(self.duration_gcd, duration);
            }
        }
        self.last_dts = Some(ts);
    }

    /// `ff_rfps_calculate` for a stream without a real rate yet; `codec_info_duration` is the sum of the packet
    /// durations from the third packet on (`codec_info_nb_frames > 1`).
    fn calculate(&self, tb_num: u32, tb_den: u32, codec_info_duration: i64) -> Option<Rational> {
        let (num, den) = (i64::from(tb_num), i64::from(tb_den));
        let tb = f64::from(tb_num) / f64::from(tb_den);
        let fine = (den / (500 * num)).max(1);
        if self.count > 15 && self.duration_gcd > fine && self.duration_gcd < i64::MAX / num {
            let d = u64::try_from(num.checked_mul(self.duration_gcd)?).ok()?;
            return Some(crate::frame_rate::reduce(u64::from(tb_den), d, INT_MAX));
        }
        if self.count <= 1 {
            return None;
        }
        let mut best_num = 0i64;
        let mut best_error = 0.01;
        let n = self.count as f64;
        for (j, errors) in self.error.iter().enumerate() {
            let rate = std_framerate(j);
            if codec_info_duration != 0 && (codec_info_duration as f64 * tb) < (1001.0 * 11.5) / rate as f64 {
                continue;
            }
            if codec_info_duration == 0 && rate < 1001 * 12 {
                continue;
            }
            if tb * self.duration_sum as f64 / n < (1001.0 * 12.0 * 0.8) / rate as f64 {
                continue;
            }
            for error in errors.variances(n) {
                if error < best_error && best_error > 0.000_000_001 {
                    best_error = error;
                    best_num = rate;
                }
            }
        }
        // Not above the time base's own rate by more than 1 %.
        if best_num != 0 && (best_num as f64 / (12 * 1001) as f64) < 1.01 * (f64::from(tb_den) / f64::from(tb_num)) {
            return Some(crate::frame_rate::reduce(
                u64::try_from(best_num).ok()?,
                12 * 1001,
                INT_MAX,
            ));
        }
        None
    }
}

/// The real frame rate `mov_read_header` estimates (`ff_rfps_calculate` after `mov_build_index` fed it) from the decode
/// times of a video track's first samples, in the time base `tb_num/tb_den`; `None` when it finds none (FFmpeg then
/// tries again while it analyses the packets, which this does not model).
pub fn header_estimate(dts: &[i64], tb_num: u32, tb_den: u32) -> Option<Rational> {
    if tb_num == 0 || tb_den == 0 {
        return None;
    }
    // `tb_unreliable` with an empty codec context: `time_base.den >= 101 * num || den < 5 * num`.
    let (num, den) = (u64::from(tb_num), u64::from(tb_den));
    if den < 101 * num && den >= 5 * num {
        return None;
    }
    let tb = f64::from(tb_num) / f64::from(tb_den);
    let mut info = Info::new();
    for &ts in dts {
        info.add_frame(ts, tb);
    }
    // No packet has been analysed yet: `codec_info_duration` is 0.
    info.calculate(tb_num, tb_den, 0)
}

/// The FLV rate guesses after packet analysis. Its 1 ms video time base is unreliable, so the real rate uses the DTS
/// grid, with the codec rate used by the caller when too few DTS values contribute. The average uses packet durations.
pub(crate) fn flv_rates(
    dts: impl Iterator<Item = i64>,
    duration: i64,
    fields: i64,
) -> (Option<Rational>, Option<Rational>) {
    const TIME_SCALE: u32 = 1000;
    let mut info = Info::new();
    for ts in dts {
        info.add_frame(ts, 1.0 / f64::from(TIME_SCALE));
    }
    let real = info.calculate(1, TIME_SCALE, duration);
    if duration <= 0 || fields <= 0 {
        let average = real.filter(|rate| {
            info.duration_sum != 0
                && info.count > 2
                && (f64::from(TIME_SCALE) * rate.den as f64 / rate.num as f64
                    - info.duration_sum as f64 / info.count as f64)
                    .abs()
                    <= 1.0
        });
        return (real, average);
    }
    let numerator = (fields as u64).saturating_mul(u64::from(TIME_SCALE));
    let estimated = crate::frame_rate::reduce(numerator, (duration as u64).saturating_mul(2), 60_000);
    let estimate = estimated.num as f64 / estimated.den as f64;
    let mut best_error = 0.01;
    let mut average = estimated;
    for index in 0..MAX_STD_TIMEBASES {
        let standard = std_framerate(index);
        let error = (estimate / (standard as f64 / (12 * 1001) as f64) - 1.0).abs();
        if error < best_error {
            best_error = error;
            average = crate::frame_rate::reduce(standard as u64, 12 * 1001, INT_MAX);
        }
    }
    (real, Some(average))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(num: u64, den: u64) -> Rational {
        Rational { num, den }
    }

    /// Decode times of `count` frames at `num/den` fps in a time scale, truncated to ticks like a muxer writes them.
    fn grid(count: usize, num: u64, den: u64, scale: u64, start: i64) -> Vec<i64> {
        (0..count as u64)
            .map(|i| start + i64::try_from(i * scale * den / num).unwrap_or(0))
            .collect()
    }

    #[test]
    fn std_framerate_covers_the_table() {
        assert_eq!(std_framerate(0), 1001);
        assert_eq!(std_framerate(287), 288 * 1001); // 24 fps
        assert_eq!(std_framerate(360), 31 * 1001 * 12);
        assert_eq!(std_framerate(390), 80 * 1001 * 12);
        assert_eq!(std_framerate(393), 24 * 1000 * 12); // 24000/1001
        assert_eq!(std_framerate(398), 48 * 1000 * 12);
    }

    #[test]
    fn header_estimate_finds_ntsc_film_in_a_16000_time_scale() {
        assert_eq!(
            header_estimate(&grid(99, 24000, 1001, 16000, 0), 1, 16000),
            Some(r(24000, 1001))
        );
    }

    #[test]
    fn header_estimate_finds_common_rates_in_90000_and_600_time_scales() {
        for (num, den) in [(30000, 1001), (25, 1), (60000, 1001), (24, 1), (50, 1), (24000, 1001)] {
            assert_eq!(
                header_estimate(&grid(99, num, den, 90000, 0), 1, 90000),
                Some(r(num, den)),
                "{num}/{den}"
            );
        }
        // QuickTime's 600: 25 ticks with an occasional 26 at 23.976 fps, still found from 99 samples.
        assert_eq!(
            header_estimate(&grid(99, 24000, 1001, 600, 0), 1, 600),
            Some(r(24000, 1001))
        );
    }

    #[test]
    fn header_estimate_uses_a_coarse_common_divisor() {
        // Constant 40 ms frames in milliseconds: the divisor 40 is coarser than 1/500 s.
        let times: Vec<i64> = (0..50).map(|i| i * 40).collect();
        assert_eq!(header_estimate(&times, 1, 1000), Some(r(25, 1)));
    }

    #[test]
    fn header_estimate_needs_two_durations_and_a_time_base() {
        assert_eq!(header_estimate(&[], 1, 16000), None);
        assert_eq!(header_estimate(&[0, 640], 1, 16000), None);
        assert_eq!(header_estimate(&grid(50, 25, 1, 90000, 0), 0, 90000), None);
        // A time base FFmpeg trusts (1/5 to 1/100 s) gets no estimate.
        assert_eq!(header_estimate(&grid(50, 25, 1, 50, 0), 1, 50), None);
    }
}
