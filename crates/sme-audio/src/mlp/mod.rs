// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007-2008 Ian Caulfield
// Copyright (c) Stratos Contributors. Modified: ported the scalar MLP/TrueHD access-unit decoder, 2026-12-08.
// Derived from: ffmpeg/libavcodec/mlpdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mlp_parse.c @ 1041abdc962f

//! Scalar reconstruction of lossless MLP and channel-based TrueHD PCM.

mod substream;
mod syntax;

use crate::ac3::{Ac3Error, bits::BitReader};
use std::fmt;
use substream::{Input, Substream};
use syntax::{legacy_header, parity};
pub use syntax::{major_crc16, truehd_native_index};

const CHANNELS: usize = 8;
const SAMPLES: usize = 160;
const TRUEHD: &[u8] = &[0xf8, 0x72, 0x6f, 0xba];
const MLP: &[u8] = &[0xf8, 0x72, 0x6f, 0xbb];

/// A malformed or unsupported access unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError(pub &'static str);

impl fmt::Display for DecodeError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(self.0)
    }
}

impl std::error::Error for DecodeError {}

impl From<Ac3Error> for DecodeError {
    fn from(_: Ac3Error) -> Self {
        Self("truncated MLP syntax")
    }
}

type Result<T> = std::result::Result<T, DecodeError>;
const INVALID: DecodeError = DecodeError("invalid MLP access unit");

/// Fields of a validated TrueHD major synchronization header.
#[derive(Debug, Clone, Copy)]
pub struct TrueHdSync {
    /// Major-sync header size, including its extension if present.
    pub header_size: usize,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// First arrangement's channel mask.
    pub stream1_layout: u64,
    /// Second arrangement's channel mask.
    pub stream2_layout: u64,
    /// Number of substreams, including an optional Atmos extension.
    pub substreams: u8,
}

#[derive(Clone, Copy)]
struct Format {
    rate: u32,
    size: usize,
    layouts: [u64; 3],
    substreams: usize,
    info: u8,
    bits: u8,
    legacy: Option<u8>,
}

impl Format {
    fn truehd(header: TrueHdSync, data: &[u8]) -> Result<Self> {
        let first = header.stream1_layout;
        let second = header.stream2_layout;
        let layouts = if header.substreams == 1 {
            let layout = if first.count_ones() == 1 && second.count_ones() == 1 {
                4
            } else if first.count_ones() == 2 && second.count_ones() == 2 {
                3
            } else {
                return Err(INVALID);
            };
            [layout, 0, 0]
        } else {
            [
                3,
                if header.substreams == 2 { second } else { first },
                if second != 0 { second } else { first },
            ]
        };
        Ok(Self {
            rate: header.sample_rate,
            size: header.header_size,
            layouts,
            substreams: usize::from(header.substreams),
            info: *data.get(17).ok_or(INVALID)?,
            bits: 24,
            legacy: None,
        })
    }

    fn max_samples(self) -> Result<usize> {
        match self.rate {
            44100 | 48000 => Ok(40),
            88200 | 96000 => Ok(80),
            176400 | 192000 => Ok(160),
            _ => Err(DecodeError("unsupported MLP sample rate")),
        }
    }
}

/// Signed 32-bit interleaved PCM with significant samples left-aligned.
#[derive(Debug)]
pub struct Frame {
    /// Samples in native channel order.
    pub samples: Vec<i32>,
    /// Native channel-layout mask.
    pub layout: u64,
    /// Sample rate in hertz.
    pub sample_rate: u32,
}

/// Stateful decoder of consecutive MLP or TrueHD access units.
pub struct Decoder {
    format: Option<Format>,
    substreams: [Substream; 3],
    buffer: [[i32; CHANNELS]; SAMPLES],
    bypass: [[i32; CHANNELS]; SAMPLES],
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            format: None,
            substreams: std::array::from_fn(|_| Substream::default()),
            buffer: [[0; CHANNELS]; SAMPLES],
            bypass: [[0; CHANNELS]; SAMPLES],
        }
    }
}

impl Decoder {
    /// Decodes one complete access unit. The caller supplies its existing validated TrueHD major-sync parser.
    /// Access units before the first major sync yield no frame.
    ///
    /// # Errors
    /// Malformed data or syntax outside the scalar decoder.
    pub fn decode(
        &mut self,
        unit: &[u8],
        truehd_sync: impl FnOnce(&[u8]) -> Option<TrueHdSync>,
    ) -> Result<Option<Frame>> {
        let result = self.decode_unit(unit, truehd_sync);
        if result.is_err() {
            *self = Self::default();
        }
        result
    }

    fn decode_unit(
        &mut self,
        unit: &[u8],
        truehd_sync: impl FnOnce(&[u8]) -> Option<TrueHdSync>,
    ) -> Result<Option<Frame>> {
        let mut bits = BitReader::new(unit);
        let length = 2 * (bits.get(16)? as usize & 0x0fff);
        if length != unit.len() || length < 4 {
            return Err(INVALID);
        }
        let body = unit.get(4..).ok_or(INVALID)?;
        let major = matches!(body.get(..4), Some(sync) if sync == TRUEHD || sync == MLP);
        if major {
            let format = if body.starts_with(TRUEHD) {
                Format::truehd(truehd_sync(body).ok_or(INVALID)?, body)?
            } else {
                legacy_header(body)?
            };
            if !(1..=4).contains(&format.substreams) || !(28..=60).contains(&format.size) {
                return Err(INVALID);
            }
            self.format = Some(format);
            for substream in &mut self.substreams {
                substream.restarted = false;
            }
        }
        let Some(format) = self.format else {
            return Ok(None);
        };
        let maximum = format.max_samples()?;
        let header_at = if major { 4 + format.size } else { 4 };
        let mut bits = BitReader::new(unit.get(header_at..).ok_or(INVALID)?);
        let mut directory = [(0, false); 4];
        for entry in directory.iter_mut().take(format.substreams) {
            let extra = bits.flag()?;
            if bits.flag()? == major {
                return Err(INVALID);
            }
            let check = bits.flag()?;
            bits.skip(1)?;
            *entry = (bits.get(12)? as usize * 2, check);
            if extra {
                if format.legacy.is_some() {
                    return Err(INVALID);
                }
                bits.skip(16)?;
            }
        }
        let payload_at = header_at + bits.position() / 8;
        let header_xor =
            parity(unit.get(..4).ok_or(INVALID)?) ^ parity(unit.get(header_at..payload_at).ok_or(INVALID)?);
        if (header_xor ^ (header_xor >> 4)) & 15 != 15 {
            return Err(DecodeError("MLP access-unit parity mismatch"));
        }
        let payload = unit.get(payload_at..).ok_or(INVALID)?;
        let final_index = format.substreams.saturating_sub(1).min(2);
        let layout = *format.layouts.get(final_index).ok_or(INVALID)?;
        let channels = layout.count_ones();
        if !(1..=CHANNELS as u32).contains(&channels) {
            return Err(INVALID);
        }

        let mut start = 0;
        let mut previous_max = 0;
        let final_coded = self.substreams.get(final_index).ok_or(INVALID)?.coded;
        let mut ended = false;
        let mut count = 0;
        for (index, ((end, check), stream)) in directory
            .into_iter()
            .zip(&mut self.substreams)
            .take(final_index + 1)
            .enumerate()
        {
            let data = payload.get(start..end).ok_or(INVALID)?;
            start = end;
            let is_final = index == final_index;
            let independent = match channels {
                6 => (format.info >> 2) & 3 != 3,
                8 => !matches!((format.info >> 4) & 7, 3 | 6 | 7),
                _ => false,
            };
            let input = Input {
                data,
                check,
                layout: *format.layouts.get(index).ok_or(INVALID)?,
                legacy: format.legacy,
                maximum,
                overlap: (!is_final).then_some((final_coded, (independent && index > 0).then_some(previous_max))),
            };
            let (size, eos) = stream.decode(input, &mut self.buffer, &mut self.bypass)?;
            previous_max = stream.max_channel;
            ended |= eos;
            if is_final {
                count = size;
            }
        }
        let state = self.substreams.get_mut(final_index).ok_or(INVALID)?;
        let samples = state.output(&mut self.buffer, &self.bypass, count, maximum, channels, format.bits)?;
        if ended {
            self.format = None;
            for stream in &mut self.substreams {
                stream.lossless = None;
            }
        }
        Ok(Some(Frame {
            samples,
            layout,
            sample_rate: format.rate,
        }))
    }
}
