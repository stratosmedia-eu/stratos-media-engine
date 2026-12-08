// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2004-2012 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2006 Xiaogang Zhang
// Copyright (c) 2011 Stefano Sabatini
// Copyright (c) 2011 Mina Nagy Zaki
// Copyright (c) Stratos Contributors. Modified: exact-phase planar float resampling, 2026-12-08.
// Derived from: ffmpeg/libswresample/resample.c @ 1041abdc962f
// Derived from: ffmpeg/libswresample/resample_template.c @ 1041abdc962f
// Derived from: ffmpeg/libswresample/swresample.c @ 1041abdc962f
// Derived from: ffmpeg/libswresample/options.c @ 1041abdc962f
// Derived from: ffmpeg/libswresample/audioconvert.c @ 1041abdc962f
// Derived from: ffmpeg/libavfilter/af_aresample.c @ 1041abdc962f

//! The default libswresample Kaiser filter for planar float data and exact rational phases.

use crate::ac3::kbd::bessel_i0;
use std::f64::consts::PI;
use std::fmt;

const FILTER_SIZE: f64 = 32.0;
const CUTOFF: f64 = 0.97;
const KAISER_BETA: f64 = 9.0;
const MAX_PHASES: usize = 1 << 10;
const MAX_CHANNELS: usize = 8;
/// One decoded media frame fits in this many samples per channel.
const MAX_FRAME_SAMPLES: usize = 65_536;
const MIN_SAMPLE_RATE: u32 = 7_350;
const MAX_SAMPLE_RATE: u32 = 192_000;

/// Why a block or a rate conversion is outside the scalar path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResampleError {
    /// A rate outside the exact-phase bounds.
    UnsupportedRates,
    /// An unsupported or mismatched channel count.
    ChannelCount,
    /// A block with inconsistent channel lengths or too many samples.
    FrameSize,
    /// Samples arrived after the filter was drained.
    Finished,
}

impl fmt::Display for ResampleError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::UnsupportedRates => "sample rates outside the exact-phase resampler",
            Self::ChannelCount => "a channel count outside the scalar resampler",
            Self::FrameSize => "invalid resampler frame size or channel lengths",
            Self::Finished => "input after resampler EOF",
        })
    }
}

impl std::error::Error for ResampleError {}

/// One rate conversion. The output is planar float. Feed successive blocks and call `finish` once at EOF.
#[derive(Debug)]
pub struct FloatResampler {
    input_rate: u32,
    output_rate: u32,
    filter: Vec<Vec<f32>>,
    taps: usize,
    step: usize,
    phase: usize,
    buffer: Vec<Vec<f32>>,
    initialized: bool,
    finished: bool,
}

impl FloatResampler {
    /// Constructs the resampler for a change of rate with a reduced output numerator of at most 1024.
    ///
    /// # Errors
    ///
    /// Unsupported rates or channel count.
    pub fn new(input_rate: u32, output_rate: u32, channels: usize) -> Result<Self, ResampleError> {
        let rates = MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE;
        if input_rate == output_rate || !rates.contains(&input_rate) || !rates.contains(&output_rate) {
            return Err(ResampleError::UnsupportedRates);
        }
        if !(1..=MAX_CHANNELS).contains(&channels) {
            return Err(ResampleError::ChannelCount);
        }
        let divisor = gcd(input_rate, output_rate);
        let phases = (output_rate / divisor) as usize;
        if phases > MAX_PHASES {
            return Err(ResampleError::UnsupportedRates);
        }
        let factor = (f64::from(output_rate) * CUTOFF / f64::from(input_rate)).min(1.0);
        let taps = ((FILTER_SIZE / factor).ceil() as usize).next_multiple_of(2);
        Ok(Self {
            input_rate,
            output_rate,
            filter: build_filter(factor, taps, phases),
            taps,
            step: (input_rate / divisor) as usize,
            phase: 0,
            buffer: vec![Vec::new(); channels],
            initialized: false,
            finished: false,
        })
    }

    /// Dates the first output sample that the next block can release, in output samples.
    ///
    /// The input time uses input samples. As in `af_aresample`, the pending filter delay is
    /// subtracted in the common time base before rounding to the output time base.
    pub fn output_pts(&self, input_pts: i64) -> Option<i64> {
        let buffered = self.buffer.first().map_or(0, Vec::len) as i128;
        let center = if self.initialized { (self.taps - 1) / 2 } else { 0 };
        let divisor = gcd(self.input_rate, self.output_rate);
        let delay =
            (buffered - center as i128) * i128::from(self.output_rate) - self.phase as i128 * i128::from(divisor);
        let rate = i128::from(self.input_rate);
        let pts = i128::from(input_pts) * i128::from(self.output_rate) - delay;
        i64::try_from((pts + pts.signum() * (rate / 2)) / rate).ok()
    }

    /// Takes one equally sized planar input block and returns all samples whose filter window is available.
    ///
    /// # Errors
    ///
    /// A frame with the wrong channel count, inconsistent lengths, more than 65,536 samples, or input after EOF.
    pub fn push(&mut self, planes: &[&[f32]]) -> Result<Vec<Vec<f32>>, ResampleError> {
        if self.finished {
            return Err(ResampleError::Finished);
        }
        let samples = planes.first().map_or(0, |plane| plane.len());
        if planes.len() != self.buffer.len() {
            return Err(ResampleError::ChannelCount);
        }
        if samples > MAX_FRAME_SAMPLES || planes.iter().any(|plane| plane.len() != samples) {
            return Err(ResampleError::FrameSize);
        }
        for (buffer, plane) in self.buffer.iter_mut().zip(planes) {
            buffer.extend_from_slice(plane);
        }
        Ok(self.resample())
    }

    /// Mirrors the buffered right edge and returns the samples delayed by the filter.
    pub fn finish(&mut self) -> Vec<Vec<f32>> {
        if self.finished {
            return vec![Vec::new(); self.buffer.len()];
        }
        self.finished = true;
        // `resample_flush`: include the last real sample at the mirror boundary.
        for plane in &mut self.buffer {
            let reflection = plane.len().min(self.taps).div_ceil(2);
            let tail: Vec<_> = plane.iter().rev().take(reflection).copied().collect();
            plane.extend(tail);
        }
        self.resample()
    }

    fn resample(&mut self) -> Vec<Vec<f32>> {
        let mut output = vec![Vec::new(); self.buffer.len()];
        if !self.initialized {
            if self.buffer.first().is_none_or(|plane| plane.len() <= self.taps) {
                return output;
            }
            // `invert_initial_buffer`: reflect the left edge without duplicating sample zero.
            let center = (self.taps - 1) / 2;
            for plane in &mut self.buffer {
                let mut padded: Vec<_> = plane.iter().skip(1).take(center).rev().copied().collect();
                padded.append(plane);
                *plane = padded;
            }
            self.initialized = true;
        }
        let samples = self.buffer.first().map_or(0, Vec::len);
        let mut consumed = 0;
        while consumed + self.taps <= samples {
            let Some(filter) = self.filter.get(self.phase) else {
                break;
            };
            for (output, buffer) in output.iter_mut().zip(&self.buffer) {
                let Some(window) = buffer.get(consumed..consumed + self.taps) else {
                    return vec![Vec::new(); self.buffer.len()];
                };
                output.push(convolve(window, filter));
            }
            let next = self.phase + self.step;
            consumed += next / self.filter.len();
            self.phase = next % self.filter.len();
        }
        for plane in &mut self.buffer {
            plane.drain(..consumed);
        }
        output
    }
}

/// `audioconvert.c`: the default float-to-s16 conversion without dither.
pub fn float_to_s16(value: f32) -> i16 {
    (value * 32_768.0).round_ties_even() as i16
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn build_filter(factor: f64, taps: usize, phases: usize) -> Vec<Vec<f32>> {
    let mut filter = vec![vec![0.0; taps]; phases];
    let mut raw = vec![0.0; taps];
    let center = (taps - 1) / 2;
    let even_phases = phases % 2 == 0;
    let phase_count = if even_phases { phases / 2 + 1 } else { phases };
    let mut norm = 0.0;
    for phase in 0..phase_count {
        let Some(row) = filter.get_mut(phase) else {
            break;
        };
        let fraction = phase as f64 / phases as f64;
        let mut sin = (PI * phase as f64 / phases as f64).sin() * if center % 2 == 0 { -1.0 } else { 1.0 };
        for (tap, value) in raw.iter_mut().enumerate() {
            let x = PI * ((tap as f64 - center as f64) - fraction) * factor;
            let sinc = if x == 0.0 {
                1.0
            } else if factor == 1.0 {
                sin / x
            } else {
                x.sin() / x
            };
            let w = 2.0 * x / (factor * taps as f64 * PI);
            *value = sinc * bessel_i0(KAISER_BETA * (1.0 - w * w).max(0.0).sqrt());
            sin = -sin;
            if phase == 0 {
                norm += *value;
            }
        }
        for (dst, &value) in row.iter_mut().zip(&raw) {
            *dst = (value / norm) as f32;
        }
        if even_phases && phase != 0 {
            if phase * 2 == phases {
                // The center phase mirrors into its own row, in increasing tap order as in `build_filter`.
                let (left, right) = row.split_at_mut(taps / 2);
                for (&value, dst) in left.iter().zip(right.iter_mut().rev()) {
                    *dst = value;
                }
            } else {
                let (built, unbuilt) = filter.split_at_mut(phase_count);
                if let (Some(built), Some(mirror)) = (built.get(phase), unbuilt.get_mut(phases - phase - phase_count)) {
                    for (&value, dst) in built.iter().zip(mirror.iter_mut().rev()) {
                        *dst = value;
                    }
                }
            }
        }
    }
    filter
}

/// The two accumulators in FFmpeg's `resample_common_float`, in the same order.
fn convolve(samples: &[f32], taps: &[f32]) -> f32 {
    let mut even = 0.0;
    let mut odd = 0.0;
    for (sample, coeff) in samples.chunks_exact(2).zip(taps.chunks_exact(2)) {
        if let ([a, b], [c, d]) = (sample, coeff) {
            even += a * c;
            odd += b * d;
        }
    }
    even + odd
}
