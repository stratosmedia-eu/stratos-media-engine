// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Alex Beregszaszi
// Copyright (c) 2009 Justin Ruggles
// Copyright (c) 2012 Mans Rullgard <mans@mansr.com>
// Copyright (c) Stratos Contributors. Modified: bounded scalar FLAC frame decoder, AUD-08a.
// Derived from: jellyfin-ffmpeg/libavcodec/flac.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/flacdata.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/flacdec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/flacdsp_template.c @ 7250de8375a4

//! Decode FLAC frames to planar signed PCM at their original sample depth.

use crate::ac3::bits::BitReader;
use crate::crc::{crc8_atm, crc16_ansi};

/// Largest FLAC frame the decoder inspects.
pub const MAX_FRAME_BYTES: usize = 4 << 20;
const MAX_BLOCK_SAMPLES: usize = u16::MAX as usize;
const MAX_LPC_ORDER: usize = 32;
const MAX_RICE_ZEROES: u32 = 1 << 20;
const BLOCK_SAMPLES: [usize; 16] = [
    0, 192, 576, 1152, 2304, 4608, 0, 0, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768,
];
const SAMPLE_RATES: [u32; 12] = [
    0, 88200, 176400, 192000, 8000, 16000, 22050, 24000, 32000, 44100, 48000, 96000,
];
const SAMPLE_DEPTHS: [u8; 8] = [0, 8, 12, 0, 16, 20, 24, 32];
const NUMBER_MINIMUM: [u64; 8] = [0, 0, 1 << 7, 1 << 11, 1 << 16, 1 << 21, 1 << 26, 1 << 31];
const FIXED_COEFFICIENTS: [&[i32]; 5] = [&[], &[1], &[2, -1], &[3, -3, 1], &[4, -6, 4, -1]];

/// The fields FLAC frames may inherit from their stream's STREAMINFO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamFormat {
    /// Expected rate in Hz.
    pub sample_rate: u32,
    /// Expected number of channels in standard FLAC channel order.
    pub channels: u8,
    /// Expected coded PCM depth in bits, from 4 to 32.
    pub bits_per_sample: u8,
    /// The largest block in the stream, in samples per channel.
    pub max_block_size: u16,
}

/// Fully validated PCM and the input length of the decoded frame.
#[derive(Debug)]
pub struct Frame {
    /// Signed samples in FLAC channel order, with the original bit depth and no extra left shift.
    pub planes: Vec<Vec<i32>>,
    /// Bytes consumed, including the frame footer CRC.
    pub consumed: usize,
    /// Block length for each PCM plane.
    pub samples_per_channel: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Channels {
    Independent(u8),
    LeftSide,
    RightSide,
    MidSide,
}

impl Channels {
    fn count(self) -> u8 {
        match self {
            Self::Independent(channels) => channels,
            _ => 2,
        }
    }

    fn subframe_depth(self, channel: u8, depth: u8) -> u8 {
        depth
            + u8::from(matches!(
                (self, channel),
                (Self::RightSide, 0) | (Self::LeftSide | Self::MidSide, 1)
            ))
    }
}

fn frame_number(bits: &mut BitReader<'_>, variable: bool) -> Option<()> {
    let first = u8::try_from(bits.get(8).ok()?).ok()?;
    let bytes = first.leading_ones();
    if bytes == 0 {
        return Some(());
    }
    if !(2..=7).contains(&bytes) {
        return None;
    }
    let mut value = u64::from(first & (0x7f >> bytes));
    for _ in 1..bytes {
        let next = bits.get(8).ok()?;
        if next & 0xc0 != 0x80 {
            return None;
        }
        value = (value << 6) | u64::from(next & 0x3f);
    }
    let minimum = *NUMBER_MINIMUM.get(bytes as usize)?;
    (value >= minimum && (variable || value < (1 << 31))).then_some(())
}

fn header(bits: &mut BitReader<'_>, data: &[u8], format: StreamFormat) -> Option<(Channels, usize)> {
    if bits.get(15).ok()? != 0x7ffc {
        return None;
    }
    let variable = bits.flag().ok()?;
    let block = bits.get(4).ok()?;
    let rate = bits.get(4).ok()?;
    let channels = match bits.get(4).ok()? {
        code @ 0..=7 => Channels::Independent(u8::try_from(code + 1).ok()?),
        8 => Channels::LeftSide,
        9 => Channels::RightSide,
        10 => Channels::MidSide,
        _ => return None,
    };
    let depth = usize::try_from(bits.get(3).ok()?).ok()?;
    if depth == 3 || bits.flag().ok()? || channels.count() != format.channels {
        return None;
    }
    if depth != 0 && *SAMPLE_DEPTHS.get(depth)? != format.bits_per_sample {
        return None;
    }
    frame_number(bits, variable)?;
    let block = match block {
        6 => usize::try_from(bits.get(8).ok()? + 1).ok()?,
        7 => usize::try_from(bits.get(16).ok()? + 1).ok()?,
        code => *BLOCK_SAMPLES.get(code as usize)?,
    };
    if block == 0 || block > usize::from(format.max_block_size) || block > MAX_BLOCK_SAMPLES {
        return None;
    }
    let rate = match rate {
        0 => format.sample_rate,
        12 => bits.get(8).ok()? * 1000,
        13 => bits.get(16).ok()?,
        14 => bits.get(16).ok()? * 10,
        code => *SAMPLE_RATES.get(code as usize)?,
    };
    if rate == 0 || rate != format.sample_rate {
        return None;
    }
    bits.skip(8).ok()?;
    (crc8_atm(data.get(..bits.position() / 8)?) == 0).then_some((channels, block))
}

// Read unary zeroes in chunks, with one terminating bit and a limit independent of the file size.
fn unary(bits: &mut BitReader<'_>, max: u32) -> Option<u32> {
    let mut zeroes = 0;
    loop {
        let count = u32::try_from(bits.bits_left().min(32)).ok()?;
        if count == 0 {
            return None;
        }
        let word = bits.clone().get(count).ok()?;
        let run = word.leading_zeros() - (32 - count);
        zeroes += run;
        if zeroes > max {
            return None;
        }
        bits.skip((run + u32::from(word != 0)) as usize).ok()?;
        if word != 0 {
            return Some(zeroes);
        }
    }
}

fn signed(bits: &mut BitReader<'_>, width: u8) -> Option<i64> {
    if width == 33 {
        let high = -i64::from(bits.get(1).ok()?) << 32;
        return Some(high | i64::from(bits.get(32).ok()?));
    }
    bits.get_signed(u32::from(width)).ok().map(i64::from)
}

fn fits_sample(sample: i64, depth: u8) -> bool {
    let half = 1i64 << (depth - 1);
    (-half..half).contains(&sample)
}

fn rice(bits: &mut BitReader<'_>, parameter: u32) -> Option<i64> {
    let quotient = u64::from(unary(bits, MAX_RICE_ZEROES)?);
    let folded = (quotient << parameter) | u64::from(bits.get(parameter).ok()?);
    let value = i64::try_from(folded >> 1).ok()? ^ -i64::try_from(folded & 1).ok()?;
    (i64::from(i32::MIN) < value && value <= i64::from(i32::MAX)).then_some(value)
}

fn reconstruct(
    bits: &mut BitReader<'_>,
    block: usize,
    depth: u8,
    coefficients: &[i32],
    shift: u32,
    mut samples: Vec<i64>,
) -> Option<Vec<i64>> {
    let method = bits.get(2).ok()?;
    if method > 1 {
        return None;
    }
    let partitions = 1usize << bits.get(4).ok()?;
    let partition_samples = block / partitions;
    let order = coefficients.len();
    if partition_samples * partitions != block || partition_samples < order {
        return None;
    }
    let parameter_bits = 4 + method;
    let escape = (1 << parameter_bits) - 1;
    for partition in 0..partitions {
        let parameter = bits.get(parameter_bits).ok()?;
        let raw_width = if parameter == escape {
            Some(u8::try_from(bits.get(5).ok()?).ok()?)
        } else {
            None
        };
        let end = (partition + 1) * partition_samples;
        while samples.len() < end {
            let residual = match raw_width {
                Some(width) => signed(bits, width)?,
                None => rice(bits, parameter)?,
            };
            let prediction: i64 = coefficients
                .iter()
                .zip(samples.iter().rev())
                .map(|(&coefficient, &sample)| i64::from(coefficient) * sample)
                .sum();
            let sample = residual + (prediction >> shift);
            if !fits_sample(sample, depth) {
                return None;
            }
            samples.push(sample);
        }
    }
    Some(samples)
}

fn subframe(bits: &mut BitReader<'_>, block: usize, depth: u8) -> Option<Vec<i64>> {
    if bits.flag().ok()? {
        return None;
    }
    let kind = bits.get(6).ok()? as usize;
    let wasted = if bits.flag().ok()? {
        u8::try_from(unary(bits, u32::from(depth.checked_sub(2)?))? + 1).ok()?
    } else {
        0
    };
    let depth = depth - wasted;
    let mut samples = match kind {
        0 => vec![signed(bits, depth)?; block],
        1 => (0..block).map(|_| signed(bits, depth)).collect::<Option<_>>()?,
        8..=12 | 32..=63 => {
            let order = if kind >= 32 { kind - 31 } else { kind - 8 };
            if order > block {
                return None;
            }
            let mut samples = Vec::with_capacity(block);
            for _ in 0..order {
                samples.push(signed(bits, depth)?);
            }
            if kind >= 32 {
                let precision = u8::try_from(bits.get(4).ok()? + 1).ok()?;
                if precision == 16 {
                    return None;
                }
                let shift = u32::try_from(bits.get_signed(5).ok()?).ok()?;
                let mut coefficients = [0; MAX_LPC_ORDER];
                let coefficients = coefficients.get_mut(..order)?;
                for coefficient in coefficients.iter_mut() {
                    *coefficient = bits.get_signed(u32::from(precision)).ok()?;
                }
                reconstruct(bits, block, depth, coefficients, shift, samples)?
            } else {
                reconstruct(bits, block, depth, FIXED_COEFFICIENTS.get(order)?, 0, samples)?
            }
        }
        _ => return None,
    };
    for sample in &mut samples {
        *sample <<= wasted;
    }
    Some(samples)
}

fn decorrelate(channels: Channels, planes: &mut [Vec<i64>]) -> Option<()> {
    if matches!(channels, Channels::Independent(_)) {
        return Some(());
    }
    let [left, right] = planes else {
        return None;
    };
    for (a, b) in left.iter_mut().zip(right) {
        match channels {
            Channels::LeftSide => *b = *a - *b,
            Channels::RightSide => *a += *b,
            Channels::MidSide => {
                let right = *a - (*b >> 1);
                *a = right + *b;
                *b = right;
            }
            Channels::Independent(_) => return None,
        }
    }
    Some(())
}

/// Decode the first complete FLAC frame. The CRC-8 and CRC-16 must both match. `None` means invalid or unsupported
/// framing or parameters. Bytes after the decoded frame remain available to a caller reading a frame sequence.
pub fn decode_frame(data: &[u8], format: StreamFormat) -> Option<Frame> {
    if !(4..=32).contains(&format.bits_per_sample) || !(1..=8).contains(&format.channels) || format.max_block_size < 16
    {
        return None;
    }
    let data = data.get(..data.len().min(MAX_FRAME_BYTES))?;
    let mut bits = BitReader::new(data);
    let (channels, block) = header(&mut bits, data, format)?;
    let mut decoded = (0..channels.count())
        .map(|channel| {
            subframe(
                &mut bits,
                block,
                channels.subframe_depth(channel, format.bits_per_sample),
            )
        })
        .collect::<Option<Vec<_>>>()?;
    let alignment = (8 - bits.position() % 8) % 8;
    if bits.get(alignment as u32).ok()? != 0 {
        return None;
    }
    bits.skip(16).ok()?;
    let consumed = bits.position() / 8;
    if crc16_ansi(data.get(..consumed)?) != 0 {
        return None;
    }
    decorrelate(channels, &mut decoded)?;
    let planes = decoded
        .into_iter()
        .map(|plane| {
            plane
                .into_iter()
                .map(|sample| {
                    if !fits_sample(sample, format.bits_per_sample) {
                        return None;
                    }
                    i32::try_from(sample).ok()
                })
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Frame {
        planes,
        consumed,
        samples_per_channel: block,
    })
}
