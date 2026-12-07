// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2005-2012 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: the timing estimates ported to Rust, TS-01, 2026-11-19.
// Derived from: ffmpeg/libavformat/demux.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/mathematics.c @ 1041abdc962f

//! The timing estimates after the analysis loop (`estimate_timings`, `demux.c:2027`; A7 §1.4).
//!
//! The [PTS end scan](pts) handles seekable `mpeg` and `mpegts`. [`estimate`] uses stream durations when available
//! and bit rate otherwise. [`update_stream_timings`] sets the format start, duration and bit rate afterward
//! (`demux.c:1790-1796`).

pub mod pts;

use super::limits::TIME_BASE_US;

/// One stream's timing facts, in its own time base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamTimes {
    /// The time base as `(num, den)`, both greater than zero.
    pub time_base: (i64, i64),
    /// `st->start_time`.
    pub start: Option<i64>,
    /// `st->duration`.
    pub duration: Option<i64>,
    /// `codecpar->bit_rate` after the analysis (the parser's running mean for raw audio); 0 when unknown.
    pub bit_rate: i64,
    /// Subtitle or data: its start and end count only when close to the others (`demux.c:1717-1718`).
    pub text: bool,
    /// A video stream that had packets (its unknown bit rate makes the sum unknown, `demux.c:1835-1840`).
    pub video_with_packets: bool,
}

/// The format's timing facts after the estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FormatTimes {
    /// `ic->start_time` in microseconds.
    pub start_us: Option<i64>,
    /// `ic->duration` in microseconds.
    pub duration_us: Option<i64>,
    /// `ic->bit_rate`; 0 when unknown.
    pub bit_rate: i64,
}

/// The method `estimate_timings` chose (`ic->duration_estimation_method`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// `AVFMT_DURATION_FROM_PTS`: the end scan of `mpeg`/`mpegts` (A7 §1.4), which the formats that need it bring.
    Pts,
    /// `AVFMT_DURATION_FROM_STREAM`.
    Stream,
    /// `AVFMT_DURATION_FROM_BITRATE`.
    BitRate,
}

/// `av_rescale_rnd(a, b, c, AV_ROUND_NEAR_INF)` for `c > 0` (`mathematics.c`): `a * b / c` rounded half away from zero,
/// computed in 128 bits; `i64::MIN` (the reference's `INT64_MIN` for an overflow) when the result does not fit.
#[must_use]
pub fn rescale(a: i64, b: i64, c: i64) -> i64 {
    if c <= 0 || b < 0 {
        return i64::MIN;
    }
    let product = i128::from(a) * i128::from(b);
    let c = i128::from(c);
    let half = c / 2;
    let value = if product >= 0 {
        (product + half) / c
    } else {
        -((-product + half) / c)
    };
    i64::try_from(value).unwrap_or(i64::MIN)
}

/// `av_rescale_q(a, bq, cq)`: `a * bq / cq` rounded to nearest (half away from zero).
#[must_use]
pub fn rescale_q(a: i64, bq: (i64, i64), cq: (i64, i64)) -> i64 {
    let b = i128::from(bq.0) * i128::from(cq.1);
    let c = i128::from(cq.0) * i128::from(bq.1);
    match (i64::try_from(b), i64::try_from(c)) {
        (Ok(b), Ok(c)) => rescale(a, b, c),
        _ => i64::MIN,
    }
}

/// `estimate_timings` without the PTS method (`demux.c:2027-2070`): from the streams when one has a duration, from the
/// bit rate otherwise, then `update_stream_timings`. `file_size` is `avio_size` (`None` when unknown), `data_offset` the
/// format's header size. Returns the method and the format's facts; the streams' durations are filled in place.
///
/// The caller asks for [`Method::Pts`] itself (formats `mpeg`/`mpegts`, seekable, size known); this function never
/// returns it.
pub fn estimate(streams: &mut [StreamTimes], file_size: Option<i64>, data_offset: i64) -> (Method, FormatTimes) {
    let mut format = FormatTimes::default();
    let method = if streams.iter().any(|s| s.duration.is_some()) {
        fill_all_stream_timings(streams, &mut format, file_size);
        Method::Stream
    } else {
        estimate_from_bit_rate(streams, &mut format, file_size, data_offset);
        Method::BitRate
    };
    update_stream_timings(streams, &mut format, file_size);
    (method, format)
}

/// `estimate_timings_from_bit_rate` (`demux.c:1816-1866`).
fn estimate_from_bit_rate(
    streams: &mut [StreamTimes],
    format: &mut FormatTimes,
    file_size: Option<i64>,
    data_offset: i64,
) {
    if format.bit_rate <= 0 {
        let mut sum = 0i64;
        for stream in streams.iter() {
            if stream.bit_rate > 0 {
                match sum.checked_add(stream.bit_rate) {
                    Some(next) => sum = next,
                    None => {
                        sum = 0;
                        break;
                    }
                }
            } else if stream.video_with_packets {
                sum = 0;
                break;
            }
        }
        format.bit_rate = sum;
    }
    if format.duration_us.is_none() && format.bit_rate != 0 {
        if let Some(size) = file_size.filter(|size| *size > data_offset) {
            let size = size - data_offset;
            for stream in streams.iter_mut() {
                let (num, den) = stream.time_base;
                if num <= i64::MAX / format.bit_rate && stream.duration.is_none() {
                    let scale = 8i64.checked_mul(den);
                    let divisor = format.bit_rate.checked_mul(num);
                    if let (Some(scale), Some(divisor)) = (scale, divisor) {
                        let duration = rescale(size, scale, divisor);
                        stream.duration = (duration != i64::MIN).then_some(duration);
                    }
                }
            }
        }
    }
}

/// `fill_all_stream_timings` (`demux.c:1799-1814`).
fn fill_all_stream_timings(streams: &mut [StreamTimes], format: &mut FormatTimes, file_size: Option<i64>) {
    update_stream_timings(streams, format, file_size);
    for stream in streams.iter_mut() {
        if stream.start.is_none() {
            if let Some(start) = format.start_us {
                stream.start = Some(rescale_q(start, (1, TIME_BASE_US), stream.time_base));
            }
            if let Some(duration) = format.duration_us {
                stream.duration = Some(rescale_q(duration, (1, TIME_BASE_US), stream.time_base));
            }
        }
    }
}

/// `update_stream_timings` (`demux.c:1705-1797`) for a file with at most one program.
pub fn update_stream_timings(streams: &[StreamTimes], format: &mut FormatTimes, file_size: Option<i64>) {
    let (mut start, mut start_text) = (i64::MAX, i64::MAX);
    let (mut end, mut end_text) = (i64::MIN, i64::MIN);
    let (mut duration, mut duration_text) = (i64::MIN, i64::MIN);
    for stream in streams {
        if let Some(stream_start) = stream.start {
            let start1 = rescale_q(stream_start, stream.time_base, (1, TIME_BASE_US));
            if stream.text {
                start_text = start_text.min(start1);
            } else {
                start = start.min(start1);
            }
            // AV_ROUND_PASS_MINMAX: an unknown duration stays unknown.
            if let Some(stream_duration) = stream.duration {
                let end1 = rescale_q(stream_duration, stream.time_base, (1, TIME_BASE_US));
                if let Some(end1) = end1.checked_add(start1) {
                    if stream.text {
                        end_text = end_text.max(end1);
                    } else {
                        end = end.max(end1);
                    }
                }
            }
        }
        if let Some(stream_duration) = stream.duration {
            let duration1 = rescale_q(stream_duration, stream.time_base, (1, TIME_BASE_US));
            if stream.text {
                duration_text = duration_text.max(duration1);
            } else {
                duration = duration.max(duration1);
            }
        }
    }
    let close = |a: i64, b: i64| i128::from(a) - i128::from(b) < i128::from(TIME_BASE_US);
    if start == i64::MAX || (start > start_text && close(start, start_text)) {
        start = start_text;
    }
    if end == i64::MIN || (end < end_text && close(end_text, end)) {
        end = end_text;
    }
    if duration == i64::MIN || (duration < duration_text && close(duration_text, duration)) {
        duration = duration_text;
    }
    if start != i64::MAX {
        format.start_us = Some(start);
        if end != i64::MIN && end >= start {
            if let Some(span) = end.checked_sub(start) {
                duration = duration.max(span);
            }
        }
    }
    if duration != i64::MIN && duration > 0 && format.duration_us.is_none() {
        format.duration_us = Some(duration);
    }
    if let (Some(size), Some(duration)) = (file_size.filter(|s| *s > 0), format.duration_us.filter(|d| *d > 0)) {
        // The reference computes in double and converts with a C cast (truncation toward zero).
        let bit_rate = size as f64 * 8.0 * TIME_BASE_US as f64 / duration as f64;
        if (0.0..=i64::MAX as f64).contains(&bit_rate) {
            format.bit_rate = bit_rate as i64;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(bit_rate: i64) -> StreamTimes {
        StreamTimes {
            time_base: (1, 90_000),
            start: Some(0),
            duration: None,
            bit_rate,
            text: false,
            video_with_packets: false,
        }
    }

    #[test]
    fn rescale_rounds_half_away_from_zero() {
        assert_eq!(rescale(3, 1, 2), 2);
        assert_eq!(rescale(-3, 1, 2), -2);
        assert_eq!(rescale(i64::MAX, 2, 1), i64::MIN);
        assert_eq!(rescale_q(1_800_000, (1, 90_000), (1, 1_000_000)), 20_000_000);
    }

    #[test]
    fn estimate_cbr_ac3_from_the_bit_rate() {
        // A7 §2: ac3.ac3, 480,000 bytes at 192 kb/s → 20.000000 s, 192,000 b/s.
        let mut streams = [audio(192_000)];
        let (method, format) = estimate(&mut streams, Some(480_000), 0);
        assert_eq!(method, Method::BitRate);
        assert_eq!(streams[0].duration, Some(1_800_000));
        assert_eq!(format.duration_us, Some(20_000_000));
        assert_eq!(format.start_us, Some(0));
        assert_eq!(format.bit_rate, 192_000);
    }

    #[test]
    fn estimate_without_bit_rate_or_size_leaves_the_duration_unknown() {
        let mut streams = [audio(0)];
        let (_, format) = estimate(&mut streams, Some(1000), 0);
        assert_eq!(format.duration_us, None);
        let mut streams = [audio(192_000)];
        let (_, format) = estimate(&mut streams, None, 0);
        assert_eq!(format.duration_us, None);
    }

    #[test]
    fn estimate_with_a_stream_duration_takes_the_streams() {
        let mut streams = [StreamTimes {
            duration: Some(900_000),
            ..audio(1)
        }];
        let (method, format) = estimate(&mut streams, Some(1_000), 0);
        assert_eq!(method, Method::Stream);
        assert_eq!(format.duration_us, Some(10_000_000));
        assert_eq!(format.bit_rate, 800);
    }
}
