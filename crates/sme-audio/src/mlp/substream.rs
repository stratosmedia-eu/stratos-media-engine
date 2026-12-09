// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007-2008 Ian Caulfield
// Copyright (c) 2009 Ramiro Polla
// Copyright (c) Stratos Contributors. Modified: ported substream reconstruction and validation, 2026-12-08.
// Derived from: ffmpeg/libavcodec/mlpdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mlpdsp.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mlp.c @ 1041abdc962f

use super::syntax::{NOISE, crc8, huffman};
use super::{BitReader, CHANNELS, DecodeError, INVALID, Result, parity, truehd_native_index};

type Row = [i32; CHANNELS];

#[derive(Default)]
struct Filter {
    order: usize,
    shift: u32,
    coeff: [i32; 8],
    history: [i32; 8],
}

impl Filter {
    fn read(&mut self, bits: &mut BitReader<'_>, iir: bool) -> Result<()> {
        self.order = bits.get(4)? as usize;
        if self.order > if iir { 4 } else { 8 } {
            return Err(INVALID);
        }
        if self.order == 0 {
            return Ok(());
        }
        self.shift = bits.get(4)?;
        let width = bits.get(5)?;
        let shift = bits.get(3)?;
        if width == 0 || width + shift > 16 {
            return Err(INVALID);
        }
        for coefficient in self.coeff.iter_mut().take(self.order) {
            *coefficient = bits.get_signed(width)? << shift;
        }
        if bits.flag()? {
            if !iir {
                return Err(INVALID);
            }
            let width = bits.get(4)?;
            let shift = bits.get(4)?;
            for value in self.history.iter_mut().take(self.order) {
                *value = bits.get_signed(width)? << shift;
            }
        }
        Ok(())
    }

    fn prediction(&self) -> i64 {
        self.history
            .iter()
            .zip(&self.coeff)
            .take(self.order)
            .map(|(&value, &coeff)| i64::from(value) * i64::from(coeff))
            .sum()
    }

    fn push(&mut self, value: i32) {
        self.history.rotate_right(1);
        if let Some(newest) = self.history.first_mut() {
            *newest = value;
        }
    }
}

#[derive(Default)]
struct Channel {
    fir: Filter,
    iir: Filter,
    offset: i32,
    bias: i32,
    codebook: u8,
    low_bits: i32,
    quant: u32,
}

impl Channel {
    fn restart(&mut self) {
        self.fir.order = 0;
        self.fir.shift = 0;
        self.iir.order = 0;
        self.iir.shift = 0;
        self.offset = 0;
        self.bias = -(1 << 23);
        self.codebook = 0;
        self.low_bits = 24;
    }

    fn params(&mut self, bits: &mut BitReader<'_>, flags: u32, changes: &mut [u8; 2]) -> Result<()> {
        let [fir_changes, iir_changes] = changes;
        if has_param(bits, flags, 3)? {
            *fir_changes += 1;
            self.fir.read(bits, false)?;
        }
        if has_param(bits, flags, 2)? {
            *iir_changes += 1;
            self.iir.read(bits, true)?;
        }
        if *fir_changes > 2 || *iir_changes > 2 || self.fir.order + self.iir.order > 8 {
            return Err(INVALID);
        }
        if self.iir.order != 0 {
            if self.fir.order != 0 && self.fir.shift != self.iir.shift {
                return Err(INVALID);
            }
            self.fir.shift = self.iir.shift;
        }
        if has_param(bits, flags, 1)? {
            self.offset = bits.get_signed(15)?;
        }
        self.codebook = bits.get(2)? as u8;
        self.low_bits = bits.get(5)? as i32;
        Ok(())
    }

    fn update_bias(&mut self) -> Result<()> {
        let remaining = self.low_bits - self.quant as i32;
        self.bias = self.offset;
        let sign_shift = if self.codebook == 0 {
            remaining - 1
        } else {
            if remaining < 0 || self.low_bits > 24 {
                return Err(INVALID);
            }
            self.bias -= 7 << remaining;
            remaining + 2 - i32::from(self.codebook)
        };
        if sign_shift >= 0 {
            self.bias -= 1 << sign_shift;
        }
        Ok(())
    }

    fn sample(&mut self, bits: &mut BitReader<'_>) -> Result<i32> {
        let width = (self.low_bits - self.quant as i32).max(0) as u32;
        let symbol = huffman(bits, self.codebook)?;
        let residual = ((symbol << width)
            .wrapping_add(bits.get(width)? as i32)
            .wrapping_add(self.bias))
            << self.quant;
        let prediction = ((self.fir.prediction() + self.iir.prediction()) >> self.fir.shift) as i32;
        let sample = prediction.wrapping_add(residual) & (-1_i32 << self.quant);
        self.fir.push(sample);
        self.iir.push(sample.wrapping_sub(prediction));
        Ok(sample)
    }
}

#[derive(Default)]
struct Matrix {
    destination: usize,
    bypass: bool,
    coeff: Row,
    noise_shift: u32,
}

#[derive(Default)]
struct Changes {
    filters: [[u8; 2]; CHANNELS],
    matrix: u8,
}

#[derive(Default)]
pub(super) struct Substream {
    pub(super) restarted: bool,
    pub(super) coded: u16,
    pub(super) max_channel: usize,
    pub(super) lossless: Option<u32>,
    min_channel: usize,
    max_matrix: usize,
    assign: [usize; CHANNELS],
    noise_type: bool,
    noise_shift: u32,
    seed: u32,
    check_sizes: bool,
    flags: u32,
    blocksize: usize,
    output_shift: [u32; CHANNELS],
    matrices: Vec<Matrix>,
    channels: [Channel; CHANNELS],
}

pub(super) struct Input<'a> {
    pub data: &'a [u8],
    pub check: bool,
    pub layout: u64,
    pub legacy: Option<u8>,
    pub maximum: usize,
    pub overlap: Option<(u16, Option<usize>)>,
}

fn has_param(bits: &mut BitReader<'_>, flags: u32, position: u32) -> Result<bool> {
    Ok(flags & (1 << position) != 0 && bits.flag()?)
}

impl Substream {
    fn restart(&mut self, bits: &mut BitReader<'_>, input: &Input<'_>) -> Result<()> {
        let start = bits.position();
        if bits.get(13)? != 0x18f5 {
            return Err(DecodeError("MLP restart sync mismatch"));
        }
        self.noise_type = bits.flag()?;
        bits.skip(16)?;
        self.min_channel = bits.get(4)? as usize;
        self.max_channel = bits.get(4)? as usize;
        self.max_matrix = bits.get(4)? as usize;
        if self.max_channel >= CHANNELS
            || self.min_channel > self.max_channel + 1
            || self.max_matrix >= if self.noise_type { CHANNELS } else { CHANNELS - 2 }
            || (self.noise_type && input.legacy.is_some())
        {
            return Err(INVALID);
        }
        self.coded = ((1 << (self.max_channel + 1)) - 1) ^ ((1 << self.min_channel) - 1);
        self.noise_shift = bits.get(4)?;
        self.seed = bits.get(23)?;
        bits.skip(19)?;
        self.check_sizes = bits.flag()?;
        let lossless = bits.get(8)? as u8;
        if input.overlap.is_none()
            && self
                .lossless
                .is_some_and(|value| parity(&value.to_le_bytes()) != lossless)
        {
            return Err(DecodeError("MLP lossless check mismatch"));
        }
        bits.skip(16)?;
        self.assign.fill(0);
        for matrix_channel in 0..=self.max_matrix {
            let assignment = bits.get(6)? as u8;
            let index = if input.legacy.is_some() {
                usize::from(assignment)
            } else {
                truehd_native_index(input.layout, assignment).ok_or(INVALID)?
            };
            if index > self.max_matrix {
                return Err(INVALID);
            }
            *self.assign.get_mut(index).ok_or(INVALID)? = matrix_channel;
        }

        // The restart CRC excludes the two leading flags and processes the final bits directly.
        let end = bits.position();
        let size = end - start + 2;
        let bytes = size / 8;
        let data = input.data.get((start - 2) / 8..).ok_or(INVALID)?;
        let (last, prefix) = data.get(..bytes).and_then(|v| v.split_last()).ok_or(INVALID)?;
        let mut crc = crc8(prefix, 0x1d, data.first().ok_or(INVALID)? & 0xc0) ^ last;
        let tail = data.get(bytes).ok_or(INVALID)?;
        for i in 0..size % 8 {
            crc = (crc << 1) ^ (0x1d & 0_u8.wrapping_sub(crc >> 7)) ^ ((tail >> (7 - i)) & 1);
        }
        if u32::from(crc) != bits.get(8)? {
            return Err(DecodeError("MLP restart checksum mismatch"));
        }

        if input.overlap.is_none() && input.legacy.is_some_and(|value| (18..=20).contains(&value)) {
            if input.layout == 0x3f {
                self.assign.swap(2, 4);
                self.assign.swap(3, 5);
            } else if let Some(reorder) = self.assign.get_mut(2..=4) {
                reorder.rotate_right(1);
            }
        }
        self.flags = 0xff;
        self.blocksize = 8;
        self.lossless = Some(0);
        self.matrices.clear();
        self.output_shift.fill(0);
        for (index, channel) in self.channels.iter_mut().enumerate() {
            channel.quant = 0;
            if (self.min_channel..=self.max_channel).contains(&index) {
                channel.restart();
            }
        }
        self.restarted = true;
        Ok(())
    }

    fn read_matrices(&mut self, bits: &mut BitReader<'_>, legacy: bool) -> Result<()> {
        let count = bits.get(4)? as usize;
        if count > if legacy { 6 } else { CHANNELS } {
            return Err(INVALID);
        }
        self.matrices.clear();
        let sources = self.max_matrix + if self.noise_type { 1 } else { 3 };
        for _ in 0..count {
            let destination = bits.get(4)? as usize;
            let frac = bits.get(4)?;
            if destination > self.max_matrix || frac > 14 {
                return Err(INVALID);
            }
            let mut matrix = Matrix {
                destination,
                bypass: bits.flag()?,
                ..Matrix::default()
            };
            for coeff in matrix.coeff.iter_mut().take(sources) {
                if bits.flag()? {
                    *coeff = bits.get_signed(frac + 2)? << (14 - frac);
                }
            }
            if self.noise_type {
                matrix.noise_shift = bits.get(4)?;
            }
            self.matrices.push(matrix);
        }
        Ok(())
    }

    fn params(&mut self, bits: &mut BitReader<'_>, input: &Input<'_>, changes: &mut Changes) -> Result<()> {
        if has_param(bits, self.flags, 0)? {
            self.flags = bits.get(8)?;
        }
        if has_param(bits, self.flags, 7)? {
            self.blocksize = bits.get(9)? as usize;
            if !(8..=input.maximum).contains(&self.blocksize) {
                return Err(INVALID);
            }
        }
        if has_param(bits, self.flags, 6)? {
            changes.matrix += 1;
            if changes.matrix > 2 {
                return Err(INVALID);
            }
            self.read_matrices(bits, input.legacy.is_some())?;
        }
        if has_param(bits, self.flags, 5)? {
            for shift in self.output_shift.iter_mut().take(self.max_matrix + 1) {
                *shift = bits.get_signed(4)?.max(0) as u32;
            }
        }
        let quant_changed = has_param(bits, self.flags, 4)?;
        if quant_changed {
            for channel in self.channels.iter_mut().take(self.max_channel + 1) {
                channel.quant = bits.get(4)?;
            }
        }
        for (index, (channel, changes)) in self
            .channels
            .iter_mut()
            .zip(&mut changes.filters)
            .take(self.max_channel + 1)
            .enumerate()
        {
            let updated = index >= self.min_channel && bits.flag()?;
            if updated {
                channel.params(bits, self.flags, changes)?;
            }
            if updated || quant_changed {
                channel.update_bias()?;
            }
        }
        Ok(())
    }

    pub(super) fn decode(&mut self, input: Input<'_>, buffer: &mut [Row], bypass: &mut [Row]) -> Result<(usize, bool)> {
        let mut bits = BitReader::new(input.data);
        let mut count = 0;
        let mut changes = Changes::default();
        loop {
            let parameters = bits.flag()?;
            if parameters && bits.flag()? {
                if count != 0 {
                    return Err(INVALID);
                }
                self.restart(&mut bits, &input)?;
            }
            if !self.restarted {
                return Err(DecodeError("missing MLP restart header"));
            }
            if parameters {
                self.params(&mut bits, &input, &mut changes)?;
            }
            if input.overlap.is_some_and(|(mask, previous_max)| {
                self.coded & mask != 0 || previous_max.is_some_and(|max| self.min_channel <= max)
            }) {
                return Ok((0, false));
            }

            let expected = if self.check_sizes {
                Some(bits.position() + bits.get(16)? as usize)
            } else {
                None
            };
            let end = count + self.blocksize;
            if end > input.maximum {
                return Err(DecodeError("too many MLP samples in access unit"));
            }
            let rows = buffer.get_mut(count..end).ok_or(INVALID)?;
            let low_rows = bypass.get_mut(count..end).ok_or(INVALID)?;
            for (row, low) in rows.iter_mut().zip(low_rows) {
                low.fill(0);
                for (value, matrix) in low.iter_mut().zip(&self.matrices) {
                    if matrix.bypass {
                        *value = bits.get(1)? as i32;
                    }
                }
                for (value, channel) in row
                    .iter_mut()
                    .zip(&mut self.channels)
                    .take(self.max_channel + 1)
                    .skip(self.min_channel)
                {
                    *value = channel.sample(&mut bits)?;
                }
            }
            count = end;
            if let Some(expected) = expected {
                if bits.position() != expected {
                    return Err(DecodeError("MLP block size check mismatch"));
                }
                bits.skip(8)?;
            }
            if bits.flag()? {
                break;
            }
        }

        bits.skip(bits.position().wrapping_neg() & 15)?;
        let ended = bits.bits_left() >= 32;
        if ended {
            if bits.get(16)? != 0xd234 {
                return Err(INVALID);
            }
            let shorten = bits.get(16)? as usize;
            if input.legacy.is_none() && shorten & 0x2000 != 0 {
                count = count.saturating_sub(shorten & 0x1fff);
            } else if input.legacy.is_some() && shorten != 0xd234 {
                return Err(INVALID);
            }
        }
        if input.check {
            let contents = input.data.get(..bits.position() / 8).ok_or(INVALID)?;
            let (last, prefix) = contents.split_last().ok_or(INVALID)?;
            if bits.get(8)? as u8 ^ parity(contents) != 0xa9 || bits.get(8)? as u8 != (crc8(prefix, 0x63, 0x3c) ^ last)
            {
                return Err(DecodeError("MLP substream checksum mismatch"));
            }
        }
        if bits.bits_left() != 0 {
            return Err(DecodeError("MLP substream length mismatch"));
        }
        Ok((count, ended))
    }

    pub(super) fn output(
        &mut self,
        buffer: &mut [Row],
        bypass: &[Row],
        count: usize,
        capacity: usize,
        channels: u32,
        bits: u8,
    ) -> Result<Vec<i32>> {
        let channels = channels as usize;
        if count == 0 || channels != self.max_matrix + 1 {
            return Err(INVALID);
        }
        let rows = buffer.get_mut(..count).ok_or(INVALID)?;
        let noise_len = capacity.next_power_of_two();
        let mut noise = [0_i8; 256];
        if self.noise_type {
            for value in noise.iter_mut().take(noise_len) {
                let index = (self.seed >> 15) as u8;
                *value = *NOISE.get(usize::from(index)).ok_or(INVALID)?;
                self.seed = (self.seed << 8) ^ u32::from(index) ^ (u32::from(index) << 5);
            }
        } else {
            for row in &mut *rows {
                let pair: &mut [i32; 2] = row
                    .get_mut(channels..channels + 2)
                    .ok_or(INVALID)?
                    .try_into()
                    .map_err(|_| INVALID)?;
                let low = (self.seed >> 7) as u16;
                *pair = [
                    i32::from((self.seed >> 15) as i8) << self.noise_shift,
                    i32::from(low as i8) << self.noise_shift,
                ];
                self.seed = (self.seed << 16) ^ u32::from(low) ^ (u32::from(low) << 5);
            }
        }
        for (matrix_index, matrix) in self.matrices.iter().enumerate() {
            let index = self.matrices.len() - matrix_index;
            let destination = matrix.destination;
            let mask = -1_i64 << self.channels.get(destination).ok_or(INVALID)?.quant;
            for (position, (row, low)) in rows.iter_mut().zip(bypass).enumerate() {
                let mut sum: i64 = row
                    .iter()
                    .zip(&matrix.coeff)
                    .map(|(&sample, &coef)| i64::from(sample) * i64::from(coef))
                    .sum();
                if matrix.noise_shift != 0 {
                    let noise_index = (index + (2 * index + 1) * position) & (noise_len - 1);
                    sum += i64::from(*noise.get(noise_index).ok_or(INVALID)?) << (matrix.noise_shift + 7);
                }
                let reconstructed = ((sum >> 14) & mask) as i32;
                *row.get_mut(destination).ok_or(INVALID)? =
                    reconstructed.wrapping_add(*low.get(matrix_index).ok_or(INVALID)?);
            }
        }
        let mut lossless = self.lossless.unwrap_or(0);
        let mut samples = Vec::with_capacity(count * channels);
        for row in rows {
            for &index in self.assign.iter().take(channels) {
                let sample = row.get(index).ok_or(INVALID)? << self.output_shift.get(index).ok_or(INVALID)?;
                lossless ^= ((sample as u32) & 0xff_ffff) << index;
                samples.push(if bits > 16 { sample << 8 } else { (sample & !255) << 8 });
            }
        }
        self.lossless = Some(lossless);
        Ok(samples)
    }
}
