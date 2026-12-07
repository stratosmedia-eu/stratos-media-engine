// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Frame-exact, sample-clock packets from a native FLAC file for audio-only transcoding.

use super::mkv_audio::flac_entry;
use super::session::{ByteRange, Packet, PacketSource};
use crate::flac_probe::read_head;
use crate::fmp4::init::{Handler, TrackInit};
use crate::malformed::{Error, Result};
use crate::source::ByteSource;
use sme_audio::flac::{MAX_FRAME_BYTES, StreamFormat, decode_frame};

const READ_WINDOW_BYTES: usize = 64 * 1024;
const UNSUPPORTED: Error = Error::Unsupported("FLAC frames disagree with the stream header");

/// The selected FLAC stream's bounded lookahead and packet clock.
pub struct FlacPacketSource {
    source: Box<dyn ByteSource>,
    format: StreamFormat,
    total_samples: u64,
    max_frame_size: usize,
    offset: u64,
    samples: u64,
    window: Vec<u8>,
    cursor: usize,
}

impl FlacPacketSource {
    /// Open native FLAC at the first audio frame. Returns the initial track and the STREAMINFO bytes for its decoder.
    pub fn open(mut source: Box<dyn ByteSource>) -> Result<(Self, TrackInit, Vec<u8>)> {
        let (metadata, prefix) = read_head(source.as_mut())?;
        let info = metadata.streaminfo;
        let max_frame_size = usize::try_from(info.max_frame_size).map_err(|_| UNSUPPORTED)?;
        if !(1..=MAX_FRAME_BYTES).contains(&max_frame_size) || info.total_samples == 0 {
            return Err(UNSUPPORTED);
        }
        let format = StreamFormat {
            sample_rate: info.sample_rate,
            channels: info.channels,
            bits_per_sample: info.bits_per_sample,
            max_block_size: info.max_block_size,
        };
        let channels = u32::from(format.channels);
        let track = TrackInit {
            track_id: 1,
            handler: Handler::Audio,
            timescale: format.sample_rate,
            duration: 0,
            language: *b"und",
            width: 0,
            height: 0,
            width_fraction: 0,
            sample_entry: flac_entry(&prefix, channels, format.sample_rate)?,
            edits: Vec::new(),
        };
        let codec_private = prefix.get(8..42).ok_or(UNSUPPORTED)?.to_vec();
        Ok((
            Self {
                source,
                format,
                total_samples: info.total_samples,
                max_frame_size,
                offset: metadata.audio_offset as u64,
                samples: 0,
                window: Vec::new(),
                cursor: 0,
            },
            track,
            codec_private,
        ))
    }
}

impl PacketSource for FlacPacketSource {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let remaining = self.source.len().saturating_sub(self.offset);
        if remaining == 0 {
            return if self.samples == self.total_samples {
                Ok(None)
            } else {
                Err(UNSUPPORTED)
            };
        }
        let needed = self
            .max_frame_size
            .min(usize::try_from(remaining).unwrap_or(usize::MAX));
        if self.window.len().saturating_sub(self.cursor) < needed {
            let length = usize::try_from(remaining.min(READ_WINDOW_BYTES.max(self.max_frame_size) as u64))
                .map_err(|_| UNSUPPORTED)?;
            self.window.resize(length, 0);
            self.source.read_exact_at(self.offset, &mut self.window)?;
            self.cursor = 0;
        }
        let window = self.window.get(self.cursor..).ok_or(UNSUPPORTED)?;
        let frame = decode_frame(window.get(..needed).ok_or(UNSUPPORTED)?, self.format).ok_or(UNSUPPORTED)?;
        let count = u32::try_from(frame.samples_per_channel).map_err(|_| UNSUPPORTED)?;
        let pts = i64::try_from(self.samples).map_err(|_| UNSUPPORTED)?;
        let offset = self.offset;
        self.samples = self
            .samples
            .checked_add(u64::from(count))
            .filter(|&n| n <= self.total_samples)
            .ok_or(UNSUPPORTED)?;
        self.offset = offset.checked_add(frame.consumed as u64).ok_or(UNSUPPORTED)?;
        self.cursor += frame.consumed;
        Ok(Some(Packet {
            stream: 0,
            dts: pts,
            pts: Some(pts),
            duration: count,
            keyframe: true,
            data: ByteRange {
                offset,
                size: u32::try_from(frame.consumed).map_err(|_| UNSUPPORTED)?,
            },
        }))
    }
}
