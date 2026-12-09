// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: use scalar S32 conversion in the TrueHD HLS source.
// Derived from: ffmpeg/libswresample/audioconvert.c @ 1041abdc962f

//! Converts native TrueHD PCM to the HLS encoder's float planes.

use super::{DEFAULT_DOWNMIX, LAYOUT_5POINT1, LAYOUT_STEREO, SourceFrame};
use crate::malformed::{Error, Result};
use crate::remux::session::PacketSource;
use crate::source::ByteSource;
use sme_audio::mlp;

// The access unit's length is represented as a 12-bit count of 16-bit words.
pub(super) const MAX_UNIT_BYTES: usize = 2 * 0x0fff;
const SAMPLES_PER_UNIT: usize = 40;

#[derive(Default)]
pub(in crate::remux) struct Decoder {
    inner: mlp::Decoder,
    layout: Option<u64>,
}

impl Decoder {
    pub(super) fn decode(&mut self, bytes: &[u8]) -> Result<Option<SourceFrame>> {
        let Some(frame) = self.decode_pcm(bytes)? else {
            return Ok(None);
        };
        let channels = frame.layout.count_ones() as usize;
        let mut planes: Vec<_> = (0..channels).map(|_| Vec::with_capacity(SAMPLES_PER_UNIT)).collect();
        for samples in frame.samples.chunks_exact(channels) {
            for (plane, sample) in planes.iter_mut().zip(samples) {
                plane.push(*sample as f32 * (1.0 / 2_147_483_648.0));
            }
        }
        Ok(Some(SourceFrame {
            planes,
            channel_layout: frame.layout,
            sample_rate: frame.sample_rate,
            samples_per_channel: SAMPLES_PER_UNIT,
            downmix: Some(DEFAULT_DOWNMIX),
        }))
    }

    fn decode_pcm(&mut self, bytes: &[u8]) -> Result<Option<mlp::Frame>> {
        if bytes.get(4..8) == Some(&[0xf8, 0x72, 0x6f, 0xbb]) {
            return Err(Error::Unsupported("an MLP access unit in a TrueHD track"));
        }
        let frame = self
            .inner
            .decode(bytes, |sync| crate::mlp_header::parse(sync).ok().map(Into::into))
            .map_err(|_| Error::Unsupported("a TrueHD access unit outside the decoder subset"))?;
        let Some(frame) = frame else {
            return if self.layout.is_none() {
                Ok(None)
            } else {
                Err(Error::Unsupported("a TrueHD discontinuity without a major sync"))
            };
        };
        let channels = match frame.layout {
            LAYOUT_STEREO => 2,
            LAYOUT_5POINT1 => 6,
            _ => return Err(Error::Unsupported("a TrueHD layout outside stereo or 5.1")),
        };
        if frame.sample_rate != 48_000 || frame.samples.len() != SAMPLES_PER_UNIT * channels {
            return Err(Error::Unsupported("a TrueHD frame outside the 48 kHz clock"));
        }
        if *self.layout.get_or_insert(frame.layout) != frame.layout {
            return Err(Error::Unsupported("a TrueHD layout that changes"));
        }
        Ok(Some(frame))
    }
}

/// Validates the complete mapped TrueHD track before HLS opens any outputs.
///
/// # Errors
/// A missing or unreadable access unit, a discontinuity, or a layout outside the transcode subset.
pub fn validate_truehd_source(
    packets: &mut dyn PacketSource,
    source: &mut dyn ByteSource,
    output_channels: u32,
) -> Result<()> {
    let mut decoder = Decoder::default();
    let mut input = [0; MAX_UNIT_BYTES];
    let mut samples = 0i128;
    let (mut first_min, mut first_max) = (i128::MIN, i128::MAX);
    // The route accepts 1 ms ticks at 48 kHz. Quantized timestamps in a continuous stream must all admit
    // the same first sample, within half a tick. This rejects holes and excess repeated ticks before writing.
    const SAMPLES_PER_TICK: i128 = 48;
    while let Some(packet) = packets.next_packet()? {
        let tick = packet
            .pts
            .ok_or(Error::Unsupported("a TrueHD packet without its own timestamp"))?;
        let origin = i128::from(tick) * SAMPLES_PER_TICK - samples;
        first_min = first_min.max(origin - SAMPLES_PER_TICK / 2);
        first_max = first_max.min(origin + SAMPLES_PER_TICK / 2);
        if first_min > first_max {
            return Err(Error::Unsupported("a discontinuity in TrueHD Matroska timestamps"));
        }
        samples += SAMPLES_PER_UNIT as i128;
        let size = usize::try_from(packet.data.size).map_err(|_| Error::Unsupported("a TrueHD packet size"))?;
        let bytes = input
            .get_mut(..size)
            .ok_or(Error::Unsupported("a TrueHD packet above the access unit size limit"))?;
        source.read_exact_at(packet.data.offset, bytes)?;
        let frame = decoder
            .decode_pcm(bytes)?
            .ok_or(Error::Unsupported("a TrueHD track that starts without a major sync"))?;
        let channels = frame.layout.count_ones();
        if channels != output_channels && !(channels == 6 && output_channels == 2) {
            return Err(Error::Unsupported(
                "a TrueHD channel conversion outside the transcode subset",
            ));
        }
    }
    if samples == 0 {
        return Err(Error::Unsupported("a TrueHD track without packets"));
    }
    Ok(())
}
