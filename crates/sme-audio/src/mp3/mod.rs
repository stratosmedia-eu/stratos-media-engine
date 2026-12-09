// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: use a bounded reservoir and scalar Layer III decoding.
// Derived from: ffmpeg/libavcodec/mpegaudiodec_template.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodecheader.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodata.c @ 1041abdc962f

//! Native MPEG Layer III decoder for complete compressed frames.

mod dct;
mod dequant;
mod huffman;
mod huffman_tables;
mod syntax;
mod synth;

use crate::ac3::Ac3Error;
use crate::ac3::bits::BitReader;
use syntax::{Granule, LONG_BANDS, PREEMPHASIS, SAMPLES, SHORT_BANDS, SideInfo};

const MAX_RESERVOIR: usize = 511;
const MPEG1_RATE: [u32; 3] = [44_100, 48_000, 32_000];
const MPEG1_BITRATE: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
const LSF_BITRATE: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

const INVALID: Ac3Error = Ac3Error::new("invalid MPEG Layer III packet");
type Result<T> = std::result::Result<T, Ac3Error>;

/// One MPEG Layer III frame as planar floating-point PCM.
#[derive(Debug)]
pub struct Frame {
    /// Number of samples per second.
    pub sample_rate: u32,
    /// PCM in channel order.
    pub planes: Vec<Vec<f32>>,
}

/// Stateful MPEG Layer III decoder. Packets must be passed in stream order.
#[derive(Default)]
pub struct Decoder {
    format: Option<(u32, usize)>,
    reservoir: Vec<u8>,
    synthesis: [synth::Synthesis; 2],
}

impl Decoder {
    /// Decodes a complete frame. At a seek, granules that need unavailable reservoir bytes use silent spectrum.
    ///
    /// # Errors
    /// The frame is malformed, the format changes, or the stream uses an unsupported coding tool.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let result = self.decode_frame(packet);
        if result.is_err() {
            *self = Self::default();
        }
        result
    }

    fn decode_frame(&mut self, packet: &[u8]) -> Result<Frame> {
        let head = u32::from_be_bytes(packet.get(..4).ok_or(INVALID)?.try_into().map_err(|_| INVALID)?);
        if head >> 21 != 0x7ff || (head >> 17) & 3 != 1 {
            return Err(INVALID);
        }
        let rate_shift = match (head >> 19) & 3 {
            3 => 0,
            2 => 1,
            0 => 2,
            _ => return Err(INVALID),
        };
        let rate_code = ((head >> 10) & 3) as usize;
        let rate = *MPEG1_RATE.get(rate_code).ok_or(INVALID)? >> rate_shift;
        let rate_index = rate_code + 3 * rate_shift;
        let lsf = rate_shift != 0;
        let rates = if lsf { LSF_BITRATE } else { MPEG1_BITRATE };
        let bit_rate = *rates.get(((head >> 12) & 15) as usize).ok_or(INVALID)?;
        let size = (if lsf { 72_000 } else { 144_000 } * bit_rate) / rate + ((head >> 9) & 1);
        if bit_rate == 0 || size as usize != packet.len() {
            return Err(INVALID);
        }
        let mode = (head >> 6) & 3;
        let channels = if mode == 3 { 1 } else { 2 };
        let extension = if mode == 1 { (head >> 4) & 3 } else { 0 };
        if extension & 1 != 0 {
            return Err(Ac3Error::new("MP3 intensity stereo"));
        }
        if *self.format.get_or_insert((rate, channels)) != (rate, channels) {
            return Err(Ac3Error::new("MP3 stream parameters change"));
        }
        let side_start = if head & 0x10000 == 0 { 6 } else { 4 };
        let side_end = side_start
            + match (lsf, channels) {
                (true, 1) => 9,
                (false, 2) => 32,
                _ => 17,
            };
        let side = packet.get(side_start..side_end).ok_or(INVALID)?;
        let mut side = SideInfo::read(side, rate_index, channels, extension == 2)?;
        let offset = self.reservoir.len().saturating_sub(side.reservoir_bytes);
        let mut missing = side.reservoir_bytes.saturating_sub(self.reservoir.len()) * 8;
        self.reservoir.extend_from_slice(packet.get(side_end..).ok_or(INVALID)?);
        let mut reader = BitReader::new(self.reservoir.get(offset..).ok_or(INVALID)?);
        let granules = if lsf { 1 } else { 2 };
        let mut planes: Vec<_> = (0..channels).map(|_| Vec::with_capacity(granules * SAMPLES)).collect();
        let mut scales = [[0; 40]; 2];
        for (index, row) in side.granules.iter_mut().take(granules).enumerate() {
            let mut spectrum = [[0.0; SAMPLES]; 2];
            if missing != 0 {
                // The scalar reference skips the whole channel granule if it starts before the retained reservoir.
                let skip = row.iter().take(channels).map(|g| g.data_bits).sum::<usize>();
                reader.skip(skip.saturating_sub(missing))?;
                missing = missing.saturating_sub(skip);
            } else {
                for ((g, values), (scales, reuse)) in row
                    .iter_mut()
                    .zip(&mut spectrum)
                    .zip(scales.iter_mut().zip(side.reuse))
                    .take(channels)
                {
                    let end = reader.position().checked_add(g.data_bits).ok_or(INVALID)?;
                    let reuse = if index == 0 { 0 } else { reuse };
                    *scales = g.read_scales(&mut reader, lsf, reuse, scales)?;
                    let coefficients = huffman::spectrum(&mut reader, end, g.region_ends, g.tables, g.count1_table)?;
                    *values = dequantize(*g, rate_index, scales, coefficients)?;
                }
                if extension == 2 {
                    let [left, right] = &mut spectrum;
                    for (left, right) in left.iter_mut().zip(right) {
                        (*left, *right) = (*left + *right, *left - *right);
                    }
                }
            }
            for ((synthesis, plane), (g, mut values)) in self
                .synthesis
                .iter_mut()
                .zip(&mut planes)
                .zip(row.iter().copied().zip(spectrum))
            {
                reorder(g, rate_index, &mut values)?;
                synthesis.granule(g, values, plane).ok_or(INVALID)?;
            }
        }
        let drop = self.reservoir.len().saturating_sub(MAX_RESERVOIR);
        self.reservoir.drain(..drop);
        Ok(Frame {
            sample_rate: rate,
            planes,
        })
    }
}

fn dequantize(g: Granule, rate: usize, scales: &[u8; 40], input: [i16; SAMPLES]) -> Result<[f32; SAMPLES]> {
    if g.mixed && rate == 8 {
        return Err(Ac3Error::new("MP3 mixed blocks at 8 kHz"));
    }
    let (long, short) = g.bands(rate);
    let gain = g.gain - 210;
    let mut output = [0.0; SAMPLES];
    let mut at = 0;
    for ((&width, &scale_factor), &pre) in LONG_BANDS
        .get(rate)
        .ok_or(INVALID)?
        .iter()
        .take(long)
        .zip(scales)
        .zip(&PREEMPHASIS)
    {
        let pre = if g.preemphasis { pre } else { 0 };
        let exponent = gain - ((i16::from(scale_factor) + pre) << g.scale_shift);
        let end = at + usize::from(width);
        for (out, &sample) in output
            .get_mut(at..end)
            .ok_or(INVALID)?
            .iter_mut()
            .zip(input.get(at..end).ok_or(INVALID)?)
        {
            *out = dequant::expand(sample, exponent).ok_or(INVALID)?;
        }
        at = end;
    }
    let mut short_scales = scales.iter().skip(long);
    for &width in SHORT_BANDS.get(rate).ok_or(INVALID)?.iter().skip(short) {
        let width = usize::from(width);
        let end = at + 3 * width;
        let out = output.get_mut(at..end).ok_or(INVALID)?;
        let band = input.get(at..end).ok_or(INVALID)?;
        for (&subgain, (out, samples)) in g
            .subblock_gain
            .iter()
            .zip(out.chunks_exact_mut(width).zip(band.chunks_exact(width)))
        {
            let scale_factor = *short_scales.next().ok_or(INVALID)?;
            let exponent = gain - subgain - (i16::from(scale_factor) << g.scale_shift);
            for (out, &sample) in out.iter_mut().zip(samples) {
                *out = dequant::expand(sample, exponent).ok_or(INVALID)?;
            }
        }
        at = end;
    }
    Ok(output)
}

// Short blocks stay in bitstream order through mid/side stereo. The hybrid filter takes interleaved bands.
fn reorder(g: Granule, rate: usize, spectrum: &mut [f32; SAMPLES]) -> Result<()> {
    if g.block_type != 2 {
        return Ok(());
    }
    if g.mixed && rate == 8 {
        return Err(Ac3Error::new("MP3 mixed blocks at 8 kHz"));
    }
    let input = *spectrum;
    let mut at = if g.mixed { 36 } else { 0 };
    let (_, short) = g.bands(rate);
    for &width in SHORT_BANDS.get(rate).ok_or(INVALID)?.iter().skip(short) {
        let width = usize::from(width);
        let end = at + 3 * width;
        let windows = input.get(at..end).ok_or(INVALID)?;
        let (first, rest) = windows.split_at_checked(width).ok_or(INVALID)?;
        let (second, third) = rest.split_at_checked(width).ok_or(INVALID)?;
        let output = spectrum.get_mut(at..end).ok_or(INVALID)?;
        for (out, ((&a, &b), &c)) in output.chunks_exact_mut(3).zip(first.iter().zip(second).zip(third)) {
            out.copy_from_slice(&[a, b, c]);
        }
        at = end;
    }
    Ok(())
}
