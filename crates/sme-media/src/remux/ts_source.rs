// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002-2003 Fabrice Bellard
// Copyright (c) 2014 Tim Walker
// Copyright (c) 2005-2012 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: TS input for fragmented MP4.
// Derived from: jellyfin-ffmpeg/libavformat/mpegts.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/hevc.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/fftools/ffmpeg_demux.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/demux.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavutil/mathematics.c @ 7250de8375a4

//! A stable single-program TS source for the MP4-based remux writers. A streaming
//! validation pass checks continuity before the writers begin. The second pass
//! reassembles PES payloads and exposes converted samples in a bounded byte window.

use super::mkv_audio::{aac_entry, ac3_entry, eac3_entry};
use super::mkv_remux::video_entry;
use super::session::{ByteRange, Packet, PacketSource};
use crate::analysis::timings::rescale_q;
use crate::avc_annexb::{avcc_from_annexb, start_codes, to_length_prefixed};
use crate::codec::CodecId;
use crate::fmp4::init::{Handler, TrackInit};
use crate::limits::MAX_PROBE_MEMORY_PER_FILE;
use crate::malformed::{Error, Malformed, Result};
use crate::probe::{Container, ProbeResult};
use crate::source::ByteSource;
use crate::ts_demux::program::{StableTables, inspect_head};
use crate::ts_demux::{TS_PACKET_SIZE, TsPacket, TsStreamDemuxer};
use crate::ts_probe::video::{Encoding, Video};
use crate::ts_probe::{AudioFormat, audio_frame};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

const CLOCK: i64 = 90_000;
const TS_TIME: (i64, i64) = (1, CLOCK);
const MICROSECONDS: (i64, i64) = (1, 1_000_000);
const VIRTUAL_BASE: u64 = 1 << 55;
const WINDOW_BYTES: usize = MAX_PROBE_MEMORY_PER_FILE as usize;
const MAX_PENDING: usize = 8192;
const SEEK_DTS_BIAS_US: i64 = 3 * 1_000_000 / 23;
const TIMESTAMP: Error = Error::Unsupported("MPEG-TS timestamp wrap, gap or discontinuity");
const STREAM: Error = Error::Unsupported("MPEG-TS stream parameters outside the remux subset");
const SEEK: Error = Error::Unsupported("MPEG-TS seek does not land on a supported keyframe");

struct Demux {
    input: Box<dyn ByteSource>,
    demux: TsStreamDemuxer,
    position: u64,
    buffer: Vec<u8>,
    stride: usize,
}

impl Demux {
    fn next(&mut self, mut stable: Option<&mut StableTables<'_>>) -> Result<Option<TsPacket>> {
        loop {
            if let Some(packet) = self.demux.next_packet()? {
                return Ok(Some(packet));
            }
            if self.position == self.input.len() {
                return Ok(None);
            }
            let size = (self.input.len() - self.position).min(self.buffer.len() as u64) as usize;
            let input = self.buffer.get_mut(..size).ok_or(STREAM)?;
            self.input.read_exact_at(self.position, input)?;
            if let Some(tables) = stable.as_deref_mut() {
                let sync = self.stride - TS_PACKET_SIZE;
                tables.check(input, self.stride, sync, self.position)?;
                if input.chunks_exact(self.stride).any(|raw| {
                    let packet = raw.get(sync..).unwrap_or_default();
                    packet.get(3).is_some_and(|b| b & 0x20 != 0)
                        && packet.get(4).is_some_and(|b| *b != 0)
                        && packet.get(5).is_some_and(|b| b & 0x80 != 0)
                }) {
                    return Err(TIMESTAMP);
                }
            }
            self.position += size as u64;
            self.demux.push(input)?;
            if self.position == self.input.len() {
                self.demux.finish();
            }
        }
    }

    fn rewind(&mut self) {
        self.demux = TsStreamDemuxer::new();
        self.position = 0;
    }
}

struct Track {
    stream: usize,
    pid: u16,
    codec: CodecId,
    video: Option<Video>,
    config: Vec<u8>,
    audio_format: Option<(AudioFormat, u32)>,
    sample_rate: Option<u32>,
    init: TrackInit,
    duration: u32,
    next_dts: Option<i64>,
    pending: VecDeque<Packet>,
}

impl Track {
    fn audio(&self) -> bool {
        self.video.is_none()
    }

    fn video_key(&self, data: &[u8]) -> bool {
        start_codes(data).iter().any(|&(start, prefix)| {
            data.get(start + prefix).is_some_and(|&header| match self.codec {
                CodecId::H264 => header & 31 == 5,
                CodecId::Hevc => matches!((header >> 1) & 63, 16..=21),
                _ => false,
            })
        })
    }

    fn timestamps(&self, pes: &TsPacket) -> Result<(i64, i64)> {
        if pes.corrupt {
            return Err(Malformed::new(pes.pos, "corrupt TS PES during remux").into());
        }
        let timestamp = |value: Option<u64>| {
            value
                .filter(|&ticks| ticks < (1 << 33) - 60 * CLOCK as u64)
                .map(|ticks| ticks as i64)
                .ok_or(TIMESTAMP)
        };
        let (dts, pts) = (timestamp(pes.dts)?, timestamp(pes.pts)?);
        if (self.audio() && dts != pts) || pts.abs_diff(dts) > CLOCK as u64 {
            return Err(TIMESTAMP);
        }
        Ok((dts, pts))
    }

    fn validate(&mut self, pes: &TsPacket, dts: i64) -> Result<()> {
        if self.next_dts.is_some_and(|next| next.abs_diff(dts) > 1) {
            return Err(TIMESTAMP);
        }
        if let Some(video) = &self.video {
            let config = video.annex_b_headers(&pes.data)?;
            if !config.is_empty() && config != self.config {
                return Err(Error::Unsupported("MPEG-TS video parameter sets changed"));
            }
            self.next_dts = dts.checked_add(i64::from(self.duration));
        } else {
            let rate = i64::from(self.sample_rate.ok_or(STREAM)?);
            let mut bytes = pes.data.as_slice();
            let mut samples = 0i64;
            while !bytes.is_empty() {
                let (parsed, length, bit_rate) = audio_frame(&self.codec, bytes)?;
                let config = (parsed, if self.codec == CodecId::Aac { 0 } else { bit_rate });
                if self.audio_format.is_some_and(|old| old != config) {
                    return Err(Error::Unsupported("MPEG-TS audio parameters changed"));
                }
                self.audio_format = Some(config);
                if i64::from(parsed.rate) != rate || parsed.samples != self.duration {
                    return Err(STREAM);
                }
                let (frame, rest) = bytes.split_at_checked(length as usize).ok_or(STREAM)?;
                if self.codec == CodecId::Aac && frame.len() <= 7 {
                    return Err(STREAM);
                }
                if self.init.sample_entry.is_empty() {
                    self.init.sample_entry = match self.codec {
                        CodecId::Aac => {
                            let header = crate::adts_header::parse(frame)?;
                            let config = [
                                (header.object_type << 3) | (header.sampling_index >> 1),
                                ((header.sampling_index & 1) << 7) | (header.channel_configuration << 3),
                            ];
                            aac_entry(&config, parsed.channels, parsed.rate)?
                        }
                        CodecId::Ac3 => ac3_entry(&[frame])?.0,
                        CodecId::Eac3 => eac3_entry(&[frame], None)?.0,
                        _ => return Err(STREAM),
                    };
                }
                bytes = rest;
                samples += i64::from(parsed.samples);
            }
            self.next_dts = dts.checked_add(rescale_q(samples, (1, rate), TS_TIME));
        }
        if self.next_dts.is_none() {
            return Err(TIMESTAMP);
        }
        Ok(())
    }
}

struct Store {
    frames: VecDeque<(u64, Vec<u8>)>,
    offset: u64,
    bytes: usize,
}

impl Store {
    fn insert(&mut self, bytes: Vec<u8>) -> Result<ByteRange> {
        let size = u32::try_from(bytes.len()).map_err(|_| STREAM)?;
        let offset = self.offset;
        self.offset = offset
            .checked_add(u64::from(size))
            .filter(|&end| end < (1 << 56))
            .ok_or(STREAM)?;
        self.bytes += bytes.len();
        self.frames.push_back((offset, bytes));
        while self.bytes > WINDOW_BYTES {
            self.bytes -= self.frames.pop_front().ok_or(STREAM)?.1.len();
        }
        Ok(ByteRange { offset, size })
    }
}

/// Advances the parsed AAC timestamp on the sample grid (`mathematics.c:191–213`, `demux.c:1142–1144`).
fn next_aac_timestamp(timestamp: i64, samples: i64, rate: i64) -> i64 {
    let frame_time = (samples, rate);
    let frame = rescale_q(timestamp, TS_TIME, frame_time);
    let current = rescale_q(frame, frame_time, TS_TIME);
    let next = rescale_q(frame + 1, frame_time, TS_TIME);
    timestamp + (next - current)
}

/// The transformed packet bytes consumed by the remux writers.
pub struct TsSampleBytes {
    store: Rc<RefCell<Store>>,
    len: u64,
}

impl ByteSource for TsSampleBytes {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        let store = self.store.borrow();
        let index = store.frames.partition_point(|(start, _)| *start < offset);
        let bytes = store
            .frames
            .get(index)
            .filter(|(start, frame)| *start == offset && frame.len() == buf.len())
            .map(|(_, frame)| frame.as_slice())
            .ok_or(Malformed::new(offset, "MPEG-TS sample outside the remux buffer"))?;
        buf.copy_from_slice(bytes);
        Ok(())
    }
}

/// A copy source on the video 90 kHz and audio sample-rate timelines.
pub struct TsPacketSource {
    input: Demux,
    tracks: Vec<Track>,
    store: Rc<RefCell<Store>>,
    read_from: u64,
    video_from: u64,
    offset_ticks: i64,
    transport_packets: bool,
    ended: bool,
}

impl TsPacketSource {
    /// Validates the copy subset and chooses the physical start for the requested seek.
    ///
    /// # Errors
    ///
    /// Refuses changing program tables, timestamp discontinuities, unsupported
    /// sample entries and seeks whose first decodable packet cannot be reproduced.
    pub fn open(
        mut input: Box<dyn ByteSource>,
        probe: &ProbeResult,
        streams: &[usize],
        seek_us: Option<i64>,
        offset_us: i64,
        transport_packets: bool,
    ) -> Result<(Self, TsSampleBytes)> {
        let Container::MpegTs { packet_size, .. } = probe.format.container else {
            return Err(STREAM);
        };
        let stride = usize::from(packet_size);
        let len = input.len();
        let mut head = vec![0; len.min(256 * 1024) as usize];
        input.read_exact_at(0, &mut head)?;
        let program = inspect_head(&head, stride, len == head.len() as u64)?;
        if program.sync != stride - TS_PACKET_SIZE || len % stride as u64 != 0 {
            return Err(Error::Unsupported("MPEG-TS remux requires complete aligned packets"));
        }

        let mut tracks = Vec::new();
        for &stream in streams {
            let info = probe.streams.get(stream).ok_or(STREAM)?;
            let pid = info
                .ffprobe_extra
                .as_ref()
                .and_then(|extra| extra.id)
                .and_then(|id| u16::try_from(id).ok())
                .ok_or(STREAM)?;
            let codec = info.codec.clone();
            let mut init = TrackInit {
                track_id: u32::try_from(tracks.len() + 1).map_err(|_| STREAM)?,
                handler: Handler::Audio,
                timescale: 48_000,
                duration: 0,
                language: info
                    .language
                    .as_deref()
                    .and_then(|tag| tag.as_bytes().try_into().ok())
                    .filter(|tag: &[u8; 3]| tag.iter().all(u8::is_ascii_lowercase))
                    .unwrap_or(*b"und"),
                width: 0,
                height: 0,
                width_fraction: 0,
                sample_entry: Vec::new(),
                edits: Vec::new(),
            };
            let (video, duration) = match codec {
                CodecId::H264 | CodecId::Hevc => {
                    let hevc = codec == CodecId::Hevc;
                    let encoding = if hevc { Encoding::Hevc } else { Encoding::Avc };
                    if info.sample_aspect_ratio.is_some_and(|sar| sar.num != sar.den) {
                        return Err(STREAM);
                    }
                    let config = if hevc {
                        hvcc(&info.codec_private)?
                    } else {
                        avcc_from_annexb(&info.codec_private)?
                    };
                    init.handler = Handler::Video;
                    init.timescale = CLOCK as u32;
                    init.width = info.width.and_then(|width| u16::try_from(width).ok()).ok_or(STREAM)?;
                    init.height = info
                        .height
                        .and_then(|height| u16::try_from(height).ok())
                        .ok_or(STREAM)?;
                    init.sample_entry = video_entry(&config, hevc, init.width, init.height)?;
                    let rate = info.avg_frame_rate.ok_or(STREAM)?;
                    let duration = rate
                        .den
                        .checked_mul(CLOCK as u64)
                        .and_then(|ticks| ticks.checked_div(rate.num))
                        .and_then(|ticks| u32::try_from(ticks).ok())
                        .filter(|&ticks| ticks > 0)
                        .ok_or(STREAM)?;
                    (Some(Video::new(encoding)), duration)
                }
                CodecId::Aac | CodecId::Ac3 if info.sample_rate == Some(44_100) => {
                    init.timescale = if transport_packets { CLOCK as u32 } else { 44_100 };
                    (None, if codec == CodecId::Aac { 1024 } else { 1536 })
                }
                CodecId::Aac | CodecId::Ac3 | CodecId::Eac3 if info.sample_rate == Some(48_000) => {
                    (None, if codec == CodecId::Aac { 1024 } else { 1536 })
                }
                _ => return Err(STREAM),
            };
            tracks.push(Track {
                stream,
                pid,
                codec,
                video,
                config: info.codec_private.clone(),
                audio_format: None,
                sample_rate: info.sample_rate,
                init,
                duration,
                next_dts: None,
                pending: VecDeque::new(),
            });
        }
        if seek_us.is_some() {
            if !transport_packets && tracks.iter().any(|track| track.codec == CodecId::Aac) {
                return Err(Error::Unsupported("MPEG-TS AAC bit rate after seeking"));
            }
            if probe
                .streams
                .iter()
                .filter(|stream| stream.kind == crate::probe::StreamKind::Video)
                .count()
                > 1
            {
                return Err(Error::Unsupported("MPEG-TS seek with more than one video stream"));
            }
        }
        if tracks.is_empty() {
            return Err(STREAM);
        }

        let start = seek_us
            .map(|seek| -> Result<i64> {
                let start = probe
                    .format
                    .start_time
                    .and_then(|time| time.in_units(1_000_000))
                    .and_then(|start| i64::try_from(start).ok())
                    .ok_or(SEEK)?;
                let bias = seek_bias_us(probe);
                let time = start
                    .checked_add(seek)
                    .and_then(|time| time.checked_sub(bias))
                    .ok_or(SEEK)?;
                Ok(rescale_q(time, MICROSECONDS, TS_TIME))
            })
            .transpose()?;
        let mut input = Demux {
            input,
            demux: TsStreamDemuxer::new(),
            position: 0,
            buffer: vec![0; stride * 1024],
            stride,
        };
        let mut read_from = None;
        let mut video_from = None;
        let seek_stream = streams.first().copied();
        let mut tables = StableTables::new(&program);
        while let Some(pes) = input.next(Some(&mut tables))? {
            let Some(track) = tracks.iter_mut().find(|track| track.pid == pes.pid) else {
                continue;
            };
            let (dts, _) = track.timestamps(&pes)?;
            track.validate(&pes, dts)?;
            if Some(track.stream) == seek_stream {
                if let Some(target) = start
                    && (dts <= target || read_from.is_none())
                {
                    read_from = Some(pes.pos);
                    video_from = None;
                }
                if video_from.is_none() && (track.audio() || track.video_key(&pes.data)) {
                    video_from = Some(pes.pos);
                }
            }
        }
        if tracks
            .iter()
            .any(|track| track.next_dts.is_none() || track.init.sample_entry.is_empty())
        {
            return Err(STREAM);
        }
        let read_from = read_from.unwrap_or(0);
        let video_from = video_from.ok_or(SEEK)?;
        input.rewind();

        let store = Rc::new(RefCell::new(Store {
            frames: VecDeque::new(),
            offset: VIRTUAL_BASE,
            bytes: 0,
        }));
        let reader = TsSampleBytes {
            store: Rc::clone(&store),
            len,
        };
        Ok((
            Self {
                input,
                tracks,
                store,
                read_from,
                video_from,
                offset_ticks: rescale_q(offset_us, MICROSECONDS, TS_TIME),
                transport_packets,
                ended: false,
            },
            reader,
        ))
    }

    /// Stream indexes paired with the MP4 sample entries and time bases.
    pub fn track_setups(&self) -> impl Iterator<Item = (usize, TrackInit)> + '_ {
        self.tracks.iter().map(|track| (track.stream, track.init.clone()))
    }

    fn ingest(&mut self, pes: TsPacket) -> Result<()> {
        let Some(track) = self.tracks.iter_mut().find(|track| track.pid == pes.pid) else {
            return Ok(());
        };
        if track.video.is_some() && pes.pos < self.video_from {
            return Ok(());
        }
        let (dts, pts) = track.timestamps(&pes)?;
        let key = track.audio() || track.video_key(&pes.data);
        let mut store = self.store.borrow_mut();
        let timescale = i64::from(track.init.timescale);
        let mut add = |dts, pts, duration, keyframe, data| -> Result<()> {
            track.pending.push_back(Packet {
                stream: track.stream,
                dts,
                pts: Some(pts),
                duration,
                keyframe,
                data: store.insert(data)?,
            });
            Ok(())
        };
        if track.video.is_some() {
            // The MP4 HLS reference retains in-band parameter sets with both HEVC tags.
            let data = if self.transport_packets {
                pes.data
            } else {
                to_length_prefixed(&pes.data)?
            };
            add(
                dts + self.offset_ticks,
                pts + self.offset_ticks,
                track.duration,
                key,
                data,
            )?;
        } else {
            let rate = i64::from(track.sample_rate.ok_or(STREAM)?);
            let mut timestamp = dts;
            let mut bytes = pes.data.as_slice();
            while !bytes.is_empty() {
                let (audio, length, _) = audio_frame(&track.codec, bytes)?;
                let (frame, rest) = bytes.split_at_checked(length as usize).ok_or(STREAM)?;
                let prefix = if track.codec == CodecId::Aac && !self.transport_packets {
                    7
                } else {
                    0
                };
                let dts = rescale_q(timestamp + self.offset_ticks, TS_TIME, (1, timescale));
                let samples = i64::from(audio.samples);
                let ticks = samples * CLOCK / rate;
                let duration = if timescale == CLOCK {
                    u32::try_from(ticks).map_err(|_| STREAM)?
                } else {
                    audio.samples
                };
                add(
                    dts,
                    dts,
                    duration,
                    true,
                    frame
                        .get(prefix..)
                        .filter(|frame| !frame.is_empty())
                        .ok_or(STREAM)?
                        .to_vec(),
                )?;
                // parse_packet supplies an already-truncated duration for AC-3. AAC lets
                // compute_pkt_fields advance using the exact sample period.
                timestamp = if track.codec == CodecId::Aac && rate == 44_100 {
                    next_aac_timestamp(timestamp, samples, rate)
                } else {
                    timestamp + ticks
                };
                bytes = rest;
            }
        }
        Ok(())
    }
}

impl PacketSource for TsPacketSource {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        while !self.ended && self.tracks.iter().any(|track| track.pending.is_empty()) {
            if self.tracks.iter().map(|track| track.pending.len()).sum::<usize>() >= MAX_PENDING {
                return Err(Error::Unsupported("MPEG-TS packet lookahead above the remux limit"));
            }
            if let Some(pes) = self.input.next(None)? {
                if pes.pos >= self.read_from {
                    self.ingest(pes)?;
                }
            } else {
                self.ended = true;
            }
        }
        let next = self
            .tracks
            .iter_mut()
            .filter(|track| !track.pending.is_empty())
            .min_by(|a, b| {
                let a_dts = a.pending.front().map_or(0, |packet| packet.dts);
                let b_dts = b.pending.front().map_or(0, |packet| packet.dts);
                (i128::from(a_dts) * i128::from(b.init.timescale))
                    .cmp(&(i128::from(b_dts) * i128::from(a.init.timescale)))
            });
        Ok(next.and_then(|track| track.pending.pop_front()))
    }
}

/// FFmpeg's CLI subtracts this bias from a TS input seek when a stream has B frames.
pub fn seek_bias_us(probe: &ProbeResult) -> i64 {
    if probe.streams.iter().any(|stream| {
        stream
            .ffprobe_extra
            .as_ref()
            .and_then(|extra| extra.has_b_frames)
            .is_some_and(|delay| delay != 0)
    }) {
        SEEK_DTS_BIAS_US
    } else {
        0
    }
}

fn hvcc(annex_b: &[u8]) -> Result<Vec<u8>> {
    let starts = start_codes(annex_b);
    let mut arrays = [None; 3];
    for (i, &(start, prefix)) in starts.iter().enumerate() {
        let end = starts.get(i + 1).map_or(annex_b.len(), |next| next.0);
        let nal = annex_b.get(start + prefix..end).ok_or(STREAM)?;
        let header = nal.first().ok_or(STREAM)?;
        let kind = (header >> 1) & 63;
        let slot = arrays
            .get_mut(usize::from(kind.checked_sub(32).ok_or(STREAM)?))
            .ok_or(STREAM)?;
        if slot.replace(nal).is_some() {
            return Err(STREAM);
        }
    }
    let [Some(vps), Some(sps), Some(pps)] = arrays else {
        return Err(STREAM);
    };
    let sps_fields = crate::hevc_sps::parse_sps_nal(sps).map_err(|_| STREAM)?;
    if sps_fields
        .vui
        .and_then(|vui| vui.min_spatial_segmentation_idc)
        .is_some_and(|minimum| minimum != 0)
    {
        return Err(Error::Unsupported(
            "HEVC spatial segmentation outside the TS remux subset",
        ));
    }
    let (vps_bits, _, _) = crate::nal_split::extract_nal(vps, vps.len());
    let (sps_bits, _, _) = crate::nal_split::extract_nal(sps, sps.len());
    let sps_prefix = *sps_bits.get(2).ok_or(STREAM)?;
    let vps_prefix = *vps_bits.get(3).ok_or(STREAM)?;
    let Some([vps_profile, vps_flags @ .., vps_level]) = vps_bits.get(6..18) else {
        return Err(STREAM);
    };
    let Some([sps_profile, sps_flags @ .., sps_level]) = sps_bits.get(3..15) else {
        return Err(STREAM);
    };
    if vps_profile >> 6 != sps_profile >> 6 {
        return Err(STREAM);
    }
    let profile = (vps_profile & 0x1f).max(sps_profile & 0x1f);
    let tier = (vps_profile | sps_profile) & 0x20;
    let mut record = vec![1, (sps_profile & 0xc0) | tier | profile];
    record.extend(vps_flags.iter().zip(sps_flags).map(|(vps, sps)| vps & sps));
    let level = if (vps_profile & 0x20) < (sps_profile & 0x20) {
        *sps_level
    } else {
        *vps_level.max(sps_level)
    };
    record.push(level);
    let chroma = u8::try_from(sps_fields.chroma_format_idc).map_err(|_| STREAM)?;
    let depth = sps_fields
        .bit_depth
        .checked_sub(8)
        .and_then(|v| u8::try_from(v).ok())
        .ok_or(STREAM)?;
    let layers = ((vps_prefix >> 1) & 7).max((sps_prefix >> 1) & 7) + 1;
    let temporal = (layers << 3) | ((sps_prefix & 1) << 2) | 3;
    record.extend_from_slice(&[
        0xf0,
        0,
        0xfc,
        0xfc | chroma,
        0xf8 | depth,
        0xf8 | depth,
        0,
        0,
        temporal,
        3,
    ]);
    for (kind, nal) in [(32, vps), (33, sps), (34, pps)] {
        let size = u16::try_from(nal.len()).map_err(|_| STREAM)?;
        record.extend_from_slice(&[kind, 0, 1]);
        record.extend_from_slice(&size.to_be_bytes());
        record.extend_from_slice(nal);
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{ReaderSource, SliceSource};
    use std::io::Cursor;

    proptest::proptest! {
        #[test]
        fn mutated_ts_remux_fixture_stays_bounded(
            edits in proptest::collection::vec((proptest::num::usize::ANY, proptest::num::u8::ANY), 0..8),
            transport_packets in proptest::bool::ANY,
        ) {
            let mut data = include_bytes!("../../tests/fixtures/ts_h264_aac_offset10.ts").to_vec();
            for (offset, value) in edits {
                let position = offset % data.len();
                data[position] = value;
            }
            if let Ok(probe) = crate::probe::probe(&mut SliceSource::new(&data)) {
                let reader = ReaderSource::new(Cursor::new(data))?;
                if let Ok((mut source, mut bytes)) = TsPacketSource::open(Box::new(reader), &probe, &[0, 1], None, 0, transport_packets) {
                    for _ in 0..16 {
                        let Ok(Some(packet)) = source.next_packet() else { break; };
                        let mut sample = vec![0; packet.data.size as usize];
                        proptest::prop_assert!(bytes.read_exact_at(packet.data.offset, &mut sample).is_ok());
                    }
                }
            }
        }
    }
}
