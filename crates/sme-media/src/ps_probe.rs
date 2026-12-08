// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2013 Christian Schmidt
// Copyright (c) 2005 Fabrice Bellard
// Copyright (c) 2002-2004 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: serve bounded MPEG program-stream probes, TS-06.
// Derived from: jellyfin-ffmpeg/libavformat/mpeg.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/demux.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/pcm-dvd.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/dvdsub_parser.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/utils.c @ 7250de8375a4

//! Bounded MPEG-PS probe with per-codec access units and a separate PES-level duration scan.

mod score;
mod video;

use self::video::Video;
use crate::analysis::limits::{Budget, PROBESIZE, STREAM_ANALYZE_US_MPEG};
use crate::analysis::timings::pts::{self, EndPacket, EndScan};
use crate::analysis::timings::{self, FormatTimes, StreamTimes};
use crate::analysis::{self, Packet, PacketSource, Stop, StreamSetup};
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::ps_pes::{PsCodec, PsPes, probe_pes};
use crate::source::{ByteSource, read_loadable};
use crate::ts_probe;

const CLOCK: i64 = 90_000;
const TIME_BASE: (i64, i64) = (1, CLOCK);
const ZERO_RATE: Rational = Rational { num: 0, den: 0 };
// The analysis charges PES payload after frame splitting. Allow additional room for packs, headers, and padding.
const HEAD_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_STREAMS: usize = 32;
const UNSUPPORTED: Error = Error::Unsupported("MPEG-PS stream or timing outside the supported subset");
const UNSUPPORTED_VIDEO: Error =
    Error::Unsupported("MPEG-PS video parameters or pictures outside the progressive I/P subset");

pub(crate) fn has_pack(data: &[u8]) -> bool {
    matches!(data, [0, 0, 1, 0xba, first, ..] if first & 0xc0 == 0x40 || first & 0xf0 == 0x20)
}

#[derive(Clone, Copy)]
struct Mark {
    end: usize,
    order: usize,
    pts: Option<i64>,
    dts: Option<i64>,
}

struct TrackInput {
    id: u16,
    codec: PsCodec,
    data: Vec<u8>,
    marks: Vec<Mark>,
}

fn timestamp(value: Option<u64>) -> Result<Option<i64>> {
    value
        .map(|ticks| {
            // No wrapped or negative timestamp model. Keep a margin around the 33-bit boundary.
            i64::try_from(ticks)
                .ok()
                .filter(|&t| t < (1i64 << 33) - 60 * CLOCK)
                .ok_or(UNSUPPORTED)
        })
        .transpose()
}

fn payload(data: &[u8], pes: PsPes) -> Result<&[u8]> {
    data.get(pes.payload_offset..pes.next_offset).ok_or(UNSUPPORTED)
}

fn collect(head: &[u8], eof: bool) -> Result<Vec<TrackInput>> {
    let mut tracks: Vec<TrackInput> = Vec::new();
    let mut offset = 0;
    for order in 0..analysis::MAX_PACKETS as usize {
        let pes = match probe_pes(head, offset) {
            Ok(Some(pes)) => pes,
            Ok(None) => return Ok(tracks),
            // A bounded prefix may stop inside a PES. Only analysis that stops within this prefix is served.
            Err(Error::Malformed(_)) if !eof && head.len().saturating_sub(offset) < 70_000 => return Ok(tracks),
            Err(error) => return Err(error),
        };
        offset = pes.next_offset;
        let index = if let Some(index) = tracks.iter().position(|track| track.id == pes.stream_id) {
            index
        } else {
            if tracks.len() == MAX_STREAMS {
                return Err(UNSUPPORTED);
            }
            tracks.push(TrackInput {
                id: pes.stream_id,
                codec: pes.codec,
                data: Vec::new(),
                marks: Vec::new(),
            });
            tracks.len() - 1
        };
        let track = tracks.get_mut(index).ok_or(UNSUPPORTED)?;
        if track.codec != pes.codec {
            return Err(UNSUPPORTED);
        }
        track.data.extend_from_slice(payload(head, pes)?);
        track.marks.push(Mark {
            end: track.data.len(),
            order,
            pts: timestamp(pes.pts)?,
            dts: timestamp(pes.dts)?,
        });
    }
    Err(Error::Unsupported("MPEG-PS packet count exceeds analysis limit"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Audio {
    rate: u32,
    channels: u32,
    layout: &'static str,
    sample_fmt: &'static str,
    bits: Option<u32>,
    bit_rate: u32,
    samples: u32,
}

impl Audio {
    fn parse(codec: &CodecId, data: &[u8]) -> Result<(Self, usize)> {
        let (header, bytes, bit_rate) = ts_probe::audio_frame(codec, data)?;
        Ok((
            Self {
                rate: header.rate,
                channels: header.channels,
                layout: header.layout,
                sample_fmt: if *codec == CodecId::Mp2 { "s16p" } else { "fltp" },
                bits: None,
                bit_rate,
                samples: header.samples,
            },
            bytes as usize,
        ))
    }

    /// `pcm_dvd_parse_header` (pcm-dvd.c:53–107). Limit the layout to the measured mono/stereo arrangement.
    fn lpcm(data: &[u8]) -> Result<Self> {
        let [_, shape, 0x80, ..] = data else {
            return Err(UNSUPPORTED);
        };
        let bits = 16 + u32::from(shape >> 6) * 4;
        let rate = [48_000, 96_000, 44_100, 32_000]
            .get(usize::from(shape >> 4 & 3))
            .copied()
            .ok_or(UNSUPPORTED)?;
        let channels = u32::from(shape & 7) + 1;
        let layout = match channels {
            1 => "mono",
            2 => "stereo",
            _ => return Err(UNSUPPORTED),
        };
        if bits == 28 {
            return Err(UNSUPPORTED);
        }
        Ok(Self {
            rate,
            channels,
            layout,
            sample_fmt: if bits == 16 { "s16" } else { "s32" },
            bits: Some(bits),
            bit_rate: channels * rate * bits,
            samples: 0,
        })
    }

    /// `get_audio_frame_duration`, utils.c:618–620,789–792, before PES parsing in the end scan.
    fn duration(self, size: usize) -> i64 {
        let samples = if let Some(bits) = self.bits {
            2 * (size.saturating_sub(3) / ((bits * 2 / 8) * self.channels) as usize) as i64
        } else {
            i64::from(self.samples)
        };
        samples * CLOCK / i64::from(self.rate)
    }
}

struct Track {
    id: u16,
    codec: CodecId,
    kind: StreamKind,
    start: Option<i64>,
    bit_rate: Option<u64>,
    audio: Option<Audio>,
    video: Option<Video>,
}

impl Track {
    fn from_input(input: TrackInput, index: usize, packets: &mut Vec<(usize, Packet)>, eof: bool) -> Result<Self> {
        let mut previous_pts = None;
        for pts in input.marks.iter().filter_map(|mark| mark.pts) {
            if previous_pts.is_some_and(|previous| pts < previous || pts - previous > 60 * CLOCK) {
                return Err(Error::Unsupported("MPEG-PS has a discontinuous presentation timeline"));
            }
            previous_pts = Some(pts);
        }
        let first = *input.marks.first().ok_or(UNSUPPORTED)?;
        let mut track = Self {
            id: input.id,
            codec: CodecId::DvdNav,
            kind: StreamKind::Data,
            start: first.pts,
            bit_rate: None,
            audio: None,
            video: None,
        };
        match input.codec {
            PsCodec::VideoNeedsProbe => {
                let (video, pictures) = Video::parse(&input.data, eof)?;
                track.codec = video.codec();
                track.kind = StreamKind::Video;
                track.bit_rate = video.stream_bit_rate();
                let step = video.frame_step();
                let (Some(pts), Some(dts)) = (first.pts, first.dts) else {
                    return Err(UNSUPPORTED);
                };
                let mut packet_mark = 0;
                for (n, picture) in pictures.into_iter().enumerate() {
                    let mark = mark_at(&input.marks, &mut packet_mark, picture.end)?;
                    let step_from_start = n as i64 * step;
                    packets.push((
                        mark.order,
                        pkt(
                            index,
                            picture.end - picture.start,
                            Some(pts + step_from_start),
                            Some(dts + step_from_start),
                            step,
                        ),
                    ));
                }
                track.video = Some(video);
            }
            PsCodec::MpegAudio | PsCodec::Ac3 => {
                track.codec = if input.codec == PsCodec::MpegAudio {
                    CodecId::Mp2
                } else {
                    CodecId::Ac3
                };
                track.kind = StreamKind::Audio;
                let mut pts = first.pts.ok_or(UNSUPPORTED)?;
                let (audio, _) = Audio::parse(&track.codec, &input.data)?;
                track.bit_rate = Some(u64::from(audio.bit_rate));
                track.audio = Some(audio);
                let mut byte_offset = 0;
                let mut packet_mark = 0;
                while let Some(tail) = input.data.get(byte_offset..).filter(|tail| !tail.is_empty()) {
                    let (shape, size) = Audio::parse(&track.codec, tail)?;
                    if shape != audio {
                        return Err(UNSUPPORTED);
                    }
                    let Some(frame) = tail.get(..size) else {
                        if !eof {
                            break;
                        }
                        return Err(UNSUPPORTED);
                    };
                    if track.codec == CodecId::Ac3 && !crate::ac3_crc::frame_crc_ok(frame) {
                        return Err(UNSUPPORTED);
                    }
                    byte_offset += size;
                    let mark = mark_at(&input.marks, &mut packet_mark, byte_offset)?;
                    let duration = audio.duration(size);
                    packets.push((mark.order, pkt(index, size, Some(pts), Some(pts), duration)));
                    pts += duration;
                }
            }
            PsCodec::PcmDvd | PsCodec::DvdSubtitle | PsCodec::DvdNav => {
                track.codec = match input.codec {
                    PsCodec::PcmDvd => CodecId::PcmDvd,
                    PsCodec::DvdSubtitle => CodecId::DvdSubtitle,
                    _ => CodecId::DvdNav,
                };
                track.kind = match track.codec {
                    CodecId::PcmDvd => StreamKind::Audio,
                    CodecId::DvdSubtitle => StreamKind::Subtitle,
                    _ => StreamKind::Data,
                };
                let mut start = 0;
                for mark in input.marks {
                    let data = input.data.get(start..mark.end).ok_or(UNSUPPORTED)?;
                    start = mark.end;
                    let duration = if track.kind == StreamKind::Audio {
                        let audio = Audio::lpcm(data)?;
                        if track.audio.is_some_and(|prev| prev != audio) {
                            return Err(UNSUPPORTED);
                        }
                        track.bit_rate = Some(u64::from(audio.bit_rate));
                        track.audio = Some(audio);
                        audio.duration(data.len())
                    } else {
                        if track.kind == StreamKind::Subtitle {
                            let valid = data.first_chunk::<4>().is_some_and(|&[a, b, c, d]| {
                                usize::from(u16::from_be_bytes([a, b])) == data.len()
                                    && (4..data.len()).contains(&usize::from(u16::from_be_bytes([c, d])))
                            });
                            if !valid {
                                return Err(Error::Unsupported(
                                    "MPEG-PS DVD subtitle spans PES packets or lacks a control sequence",
                                ));
                            }
                        }
                        0
                    };
                    packets.push((mark.order, pkt(index, data.len(), mark.pts, mark.dts, duration)));
                }
            }
            _ => return Err(UNSUPPORTED),
        }
        if track.start.is_none() && track.kind != StreamKind::Data {
            return Err(UNSUPPORTED);
        }
        Ok(track)
    }

    fn packet_duration(&self, len: usize) -> i64 {
        if let Some(video) = &self.video {
            video.raw_step()
        } else if let Some(audio) = self.audio {
            audio.duration(len)
        } else {
            0
        }
    }

    fn stream(&self, index: usize, time: StreamTimes, format: &FormatTimes) -> Result<StreamInfo> {
        let start = time
            .start
            .or_else(|| format.start_us.map(|us| timings::rescale(us, CLOCK, 1_000_000)))
            .and_then(|ticks| u64::try_from(ticks).ok())
            .ok_or(UNSUPPORTED)?;
        let duration = time
            .duration
            .or_else(|| {
                if time.start.is_some() {
                    return None;
                }
                format.duration_us.map(|us| timings::rescale(us, CLOCK, 1_000_000))
            })
            .and_then(|ticks| u64::try_from(ticks).ok());
        if !time.text && duration.is_none() {
            return Err(UNSUPPORTED);
        }
        let mime = match self.codec {
            CodecId::Ac3 => "ac-3",
            CodecId::Mp2 => "mp4a.40.33",
            _ => "",
        };
        let audio = self.audio;
        let mut stream = StreamInfo {
            index,
            kind: self.kind,
            codec: self.codec.clone(),
            profile: None,
            width: None,
            height: None,
            pix_fmt: None,
            sample_rate: audio.map(|a| a.rate),
            channels: audio.map(|a| a.channels),
            channel_layout: audio.map(|a| a.layout),
            level: None,
            bits_per_raw_sample: audio.and_then(|a| a.bits),
            nal_length_size: None,
            codec_tag: 0,
            r_frame_rate: Some(ZERO_RATE),
            avg_frame_rate: Some(ZERO_RATE),
            time_base: Rational {
                num: 1,
                den: CLOCK as u64,
            },
            duration: duration.map(|ticks| TimeValue::new(ticks, CLOCK as u32)),
            language: None,
            disposition: Disposition::default(),
            bit_rate: self.bit_rate,
            nb_frames: None,
            tags: Vec::new(),
            tags_complete: true,
            side_data: Vec::new(),
            side_data_absent: true,
            ffprobe_extra: Some(StreamExtra {
                codec_long_name: crate::codec_long_name::long_name(&self.codec).unwrap_or_default(),
                mime_codec_string: mime.to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: audio.map(|a| a.sample_fmt),
                bits_per_sample: 0,
                initial_padding: 0,
                id: Some(u32::from(self.id)),
                start_pts: start,
                duration_ts: duration,
                extradata_size: 0,
                audio_service_type: None,
            }),
            sample_aspect_ratio: None,
            display_aspect_ratio: None,
            field_order: None,
            color_range: None,
            color_space: None,
            color_transfer: None,
            color_primaries: None,
            video_signal_known: true,
            codec_private: Vec::new(),
        };
        if let Some(video) = &self.video {
            video.apply(&mut stream)?;
        }
        Ok(stream)
    }
}

fn mark_at(marks: &[Mark], cursor: &mut usize, end: usize) -> Result<Mark> {
    while let Some(mark) = marks.get(*cursor).copied() {
        if end <= mark.end {
            return Ok(mark);
        }
        *cursor += 1;
    }
    Err(UNSUPPORTED)
}

fn pkt(index: usize, size: usize, pts: Option<i64>, dts: Option<i64>, duration: i64) -> Packet {
    Packet {
        stream: index,
        size: size as u64,
        pts,
        dts,
        duration,
        params_known: true,
    }
}

struct HeadPackets {
    setups: Vec<StreamSetup>,
    packets: std::vec::IntoIter<(usize, Packet)>,
}

impl PacketSource for HeadPackets {
    fn format_name(&self) -> &'static str {
        "mpeg"
    }
    fn no_timestamps(&self) -> bool {
        false
    }
    fn no_header(&self) -> bool {
        true
    }
    fn streams(&self) -> &[StreamSetup] {
        &self.setups
    }
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        Ok(self.packets.next().map(|(_, packet)| packet))
    }
}

struct Tail<'a> {
    source: &'a mut dyn ByteSource,
    tracks: &'a [Track],
    bytes: Vec<u8>,
    cursor: usize,
}

impl EndScan for Tail<'_> {
    fn seek(&mut self, offset: u64) -> Result<()> {
        let size = self
            .source
            .len()
            .checked_sub(offset)
            .filter(|&remaining| remaining <= pts::MAX_END_WINDOW)
            .ok_or(UNSUPPORTED)?;
        self.bytes = read_loadable(self.source, offset, size)?;
        self.cursor = 0;
        Ok(())
    }

    fn next_packet(&mut self) -> Result<Option<EndPacket>> {
        let Some(pes) = probe_pes(&self.bytes, self.cursor)? else {
            return Ok(None);
        };
        self.cursor = pes.next_offset;
        let (stream, track) = self
            .tracks
            .iter()
            .enumerate()
            .find(|(_, track)| track.id == pes.stream_id)
            .ok_or(UNSUPPORTED)?;
        Ok(Some(EndPacket {
            stream,
            size: pes.payload_len as u64,
            pts: timestamp(pes.pts)?,
            duration: track.packet_duration(pes.payload_len),
        }))
    }
}

pub(crate) fn probe(source: &mut dyn ByteSource, budget: Budget) -> Result<ProbeResult> {
    if budget.probesize < PROBESIZE {
        return Err(Error::Unsupported("MPEG-PS analysis with -probesize below the default"));
    }
    if budget.analyzeduration != 0 && budget.analyzeduration < STREAM_ANALYZE_US_MPEG {
        return Err(Error::Unsupported(
            "MPEG-PS analysis with -analyzeduration below the stream default",
        ));
    }
    let size = source.len();
    let head = read_loadable(source, 0, size.min(HEAD_LIMIT))?;
    let score = score::probe_score(&head).ok_or(Error::Unsupported("low MPEG-PS probe score"))?;
    let eof = head.len() as u64 == size;
    let mut packets = Vec::new();
    let tracks = collect(&head, eof)?
        .into_iter()
        .enumerate()
        .map(|(index, input)| Track::from_input(input, index, &mut packets, eof))
        .collect::<Result<Vec<_>>>()?;
    if tracks.is_empty() || tracks.iter().all(|track| track.start.is_none()) {
        return Err(UNSUPPORTED);
    }
    packets.sort_by_key(|(order, _)| *order);
    let setups = tracks
        .iter()
        .map(|track| StreamSetup {
            kind: track.kind,
            time_base: TIME_BASE,
            full_raw: false,
            attached_pic: false,
            frame_rates_known: track.video.is_some(),
            fps_frames: 0,
            avg_frame_rate: None,
        })
        .collect();
    let result = analysis::run_with_budget(
        &mut HeadPackets {
            setups,
            packets: packets.into_iter(),
        },
        budget,
    )?;
    if budget != Budget::default() && (result.stop != Stop::Eof || !eof) {
        return Err(Error::Unsupported(
            "MPEG-PS bounded analysis with custom -probesize or -analyzeduration",
        ));
    }
    if (result.stop == Stop::Eof && !eof) || result.streams.iter().any(|facts| facts.frames == 0) {
        return Err(UNSUPPORTED);
    }
    drop(head);
    let mut times = tracks
        .iter()
        .map(|track| StreamTimes {
            time_base: TIME_BASE,
            start: track.start,
            duration: None,
            bit_rate: track
                .bit_rate
                .and_then(|rate| i64::try_from(rate).ok())
                .unwrap_or_default(),
            text: matches!(track.kind, StreamKind::Subtitle | StreamKind::Data),
            video_with_packets: track.video.is_some(),
        })
        .collect::<Vec<_>>();
    let format = pts::estimate_from_pts(
        &mut times,
        size,
        &mut Tail {
            source,
            tracks: &tracks,
            bytes: Vec::new(),
            cursor: 0,
        },
    )?;
    let streams = tracks
        .iter()
        .zip(times)
        .enumerate()
        .map(|(index, (track, time))| track.stream(index, time, &format))
        .collect::<Result<Vec<_>>>()?;
    let analysed = result
        .streams
        .iter()
        .map(|facts| facts.codec_info_duration)
        .max()
        .unwrap_or_default();
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::MpegPs,
            duration: micros(format.duration_us),
            bit_rate: u64::try_from(format.bit_rate).ok(),
            probe_score: Some(score),
            start_time: micros(format.start_us),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams,
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: result.read_size,
            micros: u64::try_from(timings::rescale(analysed, 1_000_000, CLOCK)).unwrap_or_default(),
        }),
    })
}

fn micros(ticks: Option<i64>) -> Option<TimeValue> {
    ticks
        .and_then(|ticks| u64::try_from(ticks).ok())
        .map(|ticks| TimeValue::new(ticks, 1_000_000))
}
