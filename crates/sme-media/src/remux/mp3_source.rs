// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: use complete Layer III frames and a bounded sample index.
// Derived from: ffmpeg/libavformat/mp3dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/seek.c @ 1041abdc962f

//! The raw MP3 source. Every frame is an entry in the generic seek index, including frames that use the reservoir.

use super::ac3_transcode::SourceTiming;
use super::session::{ByteRange, Packet, PacketSource};
use crate::fmp4::init::{Handler, TrackInit};
use crate::malformed::{Error, Result};
use crate::mp3::{TIME_BASE_DEN, audio_stream, id3, id3v1_entries, scan};
use crate::mp3_vbr_tag::{XingTag, parse_xing};
use crate::mpeg_audio_header::MpegAudioHeader;
use crate::probe::{Container, FormatInfo, ProbeResult, TimeValue};
use crate::source::ByteSource;

const MAX_FRAME: usize = 1441;
const MAX_INDEX_FRAMES: usize = 1 << 20;
const SYNC_LIMIT: u64 = 64 * 1024;
const READ_WINDOW: u64 = 64 * 1024;
const MAX_APE_TAG: u64 = 1 << 20;
const MP3_CLOCK: i128 = TIME_BASE_DEN as i128;
// The MP3 decoder's synthesis delay used by `mp3_parse_info_tag`.
const DECODER_DELAY: i64 = 529;
const UNSUPPORTED: Error = Error::Unsupported("an MP3 stream outside the indexed Layer III subset");

/// One indexed MP3 track with timestamps in source samples.
pub struct Mp3PacketSource {
    frames: Vec<ByteRange>,
    next: usize,
    format: MpegAudioHeader,
    tagged: bool,
    first_sample: i64,
    end_sample: i64,
}

impl Mp3PacketSource {
    /// Reads the raw MP3 frame index, including gapless metadata on the Xing or Info frame.
    /// # Errors
    /// Inconsistent framing or padding, unsupported headers, or an input read failure.
    pub fn open(input: &mut dyn ByteSource) -> Result<Self> {
        let mut start = id3::read(input)?.end;
        let end = audio_end(input)?;
        let tag = xing(&read_prefix(input, start, end, MAX_FRAME as u64)?)?;
        if let Some((size, _)) = &tag {
            start = start.checked_add(*size as u64).ok_or(UNSUPPORTED)?;
        }
        let prefix = read_prefix(input, start, end, SYNC_LIMIT + MAX_FRAME as u64 + 4)?;
        // `mp3_read_header`: search for two agreeing headers immediately after the tags.
        let (sync, format) = (0..prefix.len().min(SYNC_LIMIT as usize))
            .find_map(|index| {
                let (header, bits, size) = scan::frame_header(&prefix, index)?;
                let (_, next, _) = scan::frame_header(&prefix, index + size)?;
                (header.layer == 3 && bits & scan::MP3_MASK == next & scan::MP3_MASK).then_some((index, header))
            })
            .ok_or(UNSUPPORTED)?;
        start = start.checked_add(sync as u64).ok_or(UNSUPPORTED)?;
        let frames = index_frames(input, start, end, &format)?;
        let spf = i64::from(format.samples_per_frame);
        let decoded = i64::try_from(frames.len()).map_err(|_| UNSUPPORTED)? * spf;
        let mut first_sample = 0;
        let mut end_sample = decoded;
        let tagged = tag.is_some();
        if let Some((_, tag)) = tag {
            if tag.frames.is_some_and(|count| count as usize != frames.len()) {
                return Err(Error::Unsupported(
                    "an MP3 Xing frame count different from the frame index",
                ));
            }
            if let Some(delay) = tag.encoder_delay {
                first_sample = i64::from(delay) + DECODER_DELAY;
                if tag.frames.is_some() {
                    end_sample -= (i64::from(tag.end_padding.unwrap_or(0)) - DECODER_DELAY).max(0);
                }
            }
        }
        if first_sample >= end_sample || MP3_CLOCK % i128::from(format.sample_rate) != 0 {
            return Err(Error::Unsupported("an invalid MP3 gapless timeline"));
        }
        Ok(Self {
            frames,
            next: 0,
            format,
            tagged,
            first_sample,
            end_sample,
        })
    }

    /// Track information for a transcode when the normal probe cannot infer the duration without Xing/Info.
    /// # Errors
    /// The file does not have a supported bare Layer III frame index or supported ID3 metadata.
    pub fn probe_bare(input: &mut dyn ByteSource) -> Result<ProbeResult> {
        let source = Self::open(input)?;
        if source.tagged {
            return Err(Error::Unsupported("MP3 Xing metadata outside the normal probe subset"));
        }
        let duration = (source.end_sample as u64) * (TIME_BASE_DEN / u64::from(source.format.sample_rate));
        let size: u64 = source.frames.iter().map(|frame| u64::from(frame.size)).sum();
        let bit_rate = size * 8 * TIME_BASE_DEN / duration;
        let mut tags = id3::read(input)?.entries;
        if tags.is_empty() {
            tags = id3v1_entries(input)?;
        }
        Ok(ProbeResult {
            format: FormatInfo {
                container: Container::Mp3,
                duration: Some(TimeValue::new(duration, TIME_BASE_DEN as u32)),
                bit_rate: Some(bit_rate),
                probe_score: None,
                start_time: Some(TimeValue::new(0, TIME_BASE_DEN as u32)),
                tags,
                tags_complete: true,
                attachments_complete: true,
            },
            streams: vec![audio_stream(&source.format, 0, duration, bit_rate, Vec::new())],
            chapters: Vec::new(),
            chapters_complete: true,
            analysis_needed: None,
        })
    }

    /// Track description used for an audio transcode. The encoder supplies the sample entry.
    pub fn track_init(&self) -> TrackInit {
        TrackInit {
            track_id: 1,
            handler: Handler::Audio,
            timescale: self.format.sample_rate,
            duration: 0,
            language: *b"und",
            width: 0,
            height: 0,
            width_fraction: 0,
            sample_entry: Vec::new(),
            edits: Vec::new(),
        }
    }

    /// The decoded audio window from the Xing or Info tag, measured from packet zero.
    pub fn timing(&self) -> SourceTiming {
        SourceTiming::Gapless {
            first: self.first_sample,
            end: self.end_sample,
        }
    }

    /// Seeks backward to the frame at or before the requested time plus the stream's start time.
    /// # Errors
    /// The seek is outside the playable sample range.
    pub fn seek(&mut self, start_us: i64) -> Result<()> {
        let rate = i128::from(self.format.sample_rate);
        let origin_us = (i128::from(self.first_sample) * 1_000_000 + rate / 2) / rate;
        // `seek_frame_generic` searches the raw MP3 clock, before the decoder moves the first frame's PTS.
        let ticks = ((i128::from(start_us) + origin_us) * MP3_CLOCK + 500_000) / 1_000_000;
        let ticks_per_sample = MP3_CLOCK / rate;
        if ticks < 0 || ticks >= i128::from(self.end_sample) * ticks_per_sample {
            return Err(Error::Unsupported("an MP3 seek outside the playable sample range"));
        }
        let ticks_per_frame = ticks_per_sample * i128::from(self.format.samples_per_frame);
        self.next = usize::try_from(ticks / ticks_per_frame).map_err(|_| UNSUPPORTED)?;
        Ok(())
    }
}

impl PacketSource for Mp3PacketSource {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let Some(&data) = self.frames.get(self.next) else {
            return Ok(None);
        };
        let duration = u32::from(self.format.samples_per_frame);
        let pts = i64::try_from(self.next).map_err(|_| UNSUPPORTED)? * i64::from(duration);
        self.next += 1;
        Ok(Some(Packet {
            stream: 0,
            dts: pts,
            pts: Some(pts),
            duration,
            keyframe: true,
            data,
        }))
    }
}

fn xing(prefix: &[u8]) -> Result<Option<(usize, XingTag)>> {
    if prefix.get(36..40) == Some(b"VBRI") {
        return Err(Error::Unsupported("an MP3 VBRI header"));
    }
    let Some((header, _, size)) = scan::frame_header(prefix, 0) else {
        return Ok(None);
    };
    if header.layer != 3 {
        return Err(UNSUPPORTED);
    }
    let tag_offset = 4 + match (header.version_id == 3, header.channels == 1) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    };
    let Some(candidate) = prefix.get(tag_offset..size) else {
        return Ok(None);
    };
    if !matches!(candidate.get(..4), Some(b"Info" | b"Xing")) {
        return Ok(None);
    }
    let tag = parse_xing(candidate)?;
    if tag.frames.unwrap_or(0) == 0 && tag.bytes.unwrap_or(0) == 0 {
        return Err(Error::Unsupported("an MP3 Xing header without a size or frame count"));
    }
    Ok(Some((size, tag)))
}

fn read_prefix(input: &mut dyn ByteSource, start: u64, end: u64, capacity: u64) -> Result<Vec<u8>> {
    let count = end.checked_sub(start).ok_or(UNSUPPORTED)?.min(capacity);
    let mut bytes = vec![0; usize::try_from(count).map_err(|_| UNSUPPORTED)?];
    input.read_exact_at(start, &mut bytes)?;
    Ok(bytes)
}

fn audio_end(input: &mut dyn ByteSource) -> Result<u64> {
    let mut end = input.len();
    if end >= 128 {
        let mut id3v1 = [0; 3];
        input.read_exact_at(end - 128, &mut id3v1)?;
        if &id3v1 == b"TAG" {
            end -= 128;
        }
    }
    if end >= 32 {
        let footer = read_prefix(input, end - 32, end, 32)?;
        if footer.starts_with(b"APETAGEX") {
            let size = footer
                .get(12..16)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .ok_or(UNSUPPORTED)?;
            let size = u64::from(u32::from_le_bytes(size));
            if !(32..=MAX_APE_TAG).contains(&size) || size > end {
                return Err(Error::Unsupported("an MP3 APE tag outside the supported bounds"));
            }
            let base = end.saturating_sub(size + 32);
            let tag = read_prefix(input, base, end, size + 32)?;
            let tag = crate::apetag::parse(&tag)?.ok_or(UNSUPPORTED)?;
            if tag.items.iter().any(|item| match &item.value {
                crate::apetag::ApeValue::Text(bytes) => std::str::from_utf8(bytes).is_err(),
                crate::apetag::ApeValue::Binary { .. } => true,
            }) {
                return Err(Error::Unsupported("an MP3 APE tag with binary or non-UTF-8 values"));
            }
            end = base + tag.tag_start as u64;
        }
    }
    Ok(end)
}

fn index_frames(
    input: &mut dyn ByteSource,
    mut offset: u64,
    end: u64,
    format: &MpegAudioHeader,
) -> Result<Vec<ByteRange>> {
    let mut frames = Vec::new();
    let mut window = Vec::new();
    let mut cursor = 0;
    while offset < end {
        if window.len().saturating_sub(cursor) < 4 {
            window = read_prefix(input, offset, end, READ_WINDOW)?;
            cursor = 0;
        }
        let (header, _, size) = scan::frame_header(&window, cursor)
            .ok_or(Error::Unsupported("an MP3 free-format or invalid frame header"))?;
        if header.layer != 3
            || header.sample_rate != format.sample_rate
            || header.channels != format.channels
            || header.samples_per_frame != format.samples_per_frame
            || size > MAX_FRAME
            || frames.len() == MAX_INDEX_FRAMES
        {
            return Err(UNSUPPORTED);
        }
        let next = offset
            .checked_add(size as u64)
            .filter(|&next| next <= end)
            .ok_or(UNSUPPORTED)?;
        frames.push(ByteRange {
            offset,
            size: u32::try_from(size).map_err(|_| UNSUPPORTED)?,
        });
        offset = next;
        cursor += size;
    }
    Ok(frames)
}
