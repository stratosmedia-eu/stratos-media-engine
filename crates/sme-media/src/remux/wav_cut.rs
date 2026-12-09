// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. Modified: use the scalar filter clock for PCM cut duration, 2026-12-08.
// Derived from: ffmpeg/libavfilter/trim.c @ 1041abdc962f
// Derived from: ffmpeg/fftools/ffmpeg_enc.c @ 1041abdc962f

//! Decode and trim the audio of a fingerprinting cut before opening the output file.

use super::ac3_transcode::{AudioTiming, Decoder, SourceClock, SourceCodec};
use super::session::PacketSource;
use super::wav::SAMPLE_RATE;
use crate::malformed::{Error, Result};
use crate::source::ByteSource;
use sme_audio::rematrix::MixToMono;
use sme_audio::resample::{FloatResampler, float_to_s16};

/// PCM held before opening the output, in samples (64 MiB).
pub const MAX_SAMPLES: usize = 32 * 1024 * 1024;
const MAX_PACKET_BYTES: u32 = 65_536;
const UNSUPPORTED: Error = Error::Unsupported("audio outside the WAV fingerprint filter");

struct Pcm {
    samples: Vec<i16>,
    duration: Option<(i64, i64)>,
    first_pts: Option<i64>,
}

impl Pcm {
    fn append(&mut self, planes: &[Vec<f32>], mix: MixToMono, pts: i64) -> Result<bool> {
        let count = planes.first().map_or(0, Vec::len);
        if count == 0 {
            return Ok(false);
        }
        // The encoder stops at the first whole frame whose PTS reaches the recording time.
        if self
            .duration
            .is_some_and(|(us, _)| i128::from(pts) * 1_000_000 >= i128::from(us) * i128::from(SAMPLE_RATE))
        {
            return Ok(true);
        }
        let first = *self.first_pts.get_or_insert(pts);
        // Output atrim is after format conversion. Its duration is measured from the first output sample PTS.
        let limit = self
            .duration
            .map(|(_, duration)| (i128::from(first) + i128::from(duration) - i128::from(pts)).max(0));
        let take = limit.map_or(count, |limit| usize::try_from(limit).unwrap_or(usize::MAX).min(count));
        if self.samples.len().saturating_add(take) > MAX_SAMPLES {
            return Err(Error::Unsupported("WAV PCM exceeds the buffer limit"));
        }
        let mono = mix.apply(planes).map_err(Error::Unsupported)?;
        self.samples.extend(mono.into_iter().take(take).map(float_to_s16));
        Ok(limit.is_some_and(|limit| limit <= count as i128))
    }
}

/// Decodes a bounded mono PCM cut with a Matroska or MP4 sample clock.
/// The optional duration is given in microseconds and rounded WAV samples.
///
/// # Errors
/// The packet source, decoder, timing, layout, or sample rate is outside the reproduced subset.
pub fn decode(
    packets: &mut dyn PacketSource,
    bytes: &mut dyn ByteSource,
    audio: usize,
    codec: SourceCodec,
    clock: SourceClock,
    duration: Option<(i64, i64)>,
) -> Result<Vec<i16>> {
    let mp3 = codec == SourceCodec::Mp3;
    let aac = matches!(codec, SourceCodec::Aac { .. });
    let mut decoder = Decoder::new(codec)?;
    let shift = clock.pts_shift;
    let mut timing = AudioTiming::new(audio, clock, Some(0));
    let mut pcm = Pcm {
        samples: Vec::new(),
        duration,
        first_pts: None,
    };
    let mut filter = None;
    while let Some(mut packet) = packets.next_packet()? {
        if packet.stream != audio {
            continue;
        }
        let pts = packet.pts.unwrap_or(packet.dts).checked_add(shift).ok_or(UNSUPPORTED)?;
        packet.pts = Some(pts);
        if packet.data.size > MAX_PACKET_BYTES {
            return Err(Error::Unsupported("an oversized WAV source audio packet"));
        }
        let mut compressed = vec![0; packet.data.size as usize];
        bytes.read_exact_at(packet.data.offset, &mut compressed)?;
        let frame = decoder.decode(&compressed)?.ok_or(UNSUPPORTED)?;
        if frame.planes.len() == 1 && !mp3 {
            return Err(UNSUPPORTED);
        }
        let mix = MixToMono::new(frame.channel_layout, frame.downmix.as_ref()).ok_or(UNSUPPORTED)?;
        let rate = frame.sample_rate;
        let count = frame.samples_per_channel;
        if !mp3 && !matches!(rate, 44_100 | 48_000) {
            return Err(Error::Unsupported("WAV source rate other than 44.1 or 48 kHz"));
        }
        let Some((pts, from, to)) = timing.place(packet, rate, count, aac)? else {
            continue;
        };
        let (resampler, current_mix, input_rate, next_pts) = match &mut filter {
            Some(state) => state,
            slot => slot.insert((
                FloatResampler::new(rate, SAMPLE_RATE, frame.planes.len()).map_err(|_| UNSUPPORTED)?,
                mix,
                rate,
                0,
            )),
        };
        if rate != *input_rate || mix != *current_mix {
            return Err(Error::Unsupported("WAV audio format or mix levels change"));
        }
        let input: Vec<_> = frame
            .planes
            .iter()
            .map(|plane| plane.get(from..to))
            .collect::<Option<_>>()
            .ok_or(UNSUPPORTED)?;
        let pts = resampler.output_pts(pts).ok_or(UNSUPPORTED)?;
        let output = resampler.push(&input).map_err(|_| UNSUPPORTED)?;
        *next_pts = pts
            .checked_add(output.first().map_or(0, Vec::len) as i64)
            .ok_or(UNSUPPORTED)?;
        // swresample filters the source channels before the normalized mono matrix when reducing channels.
        if pcm.append(&output, mix, pts)? {
            return Ok(pcm.samples);
        }
    }
    if let Some((mut resampler, mix, _, next_pts)) = filter {
        pcm.append(&resampler.finish(), mix, next_pts)?;
    }
    Ok(pcm.samples)
}
