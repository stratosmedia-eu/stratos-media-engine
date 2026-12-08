// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002-2003 Fabrice Bellard
// Copyright (c) 2005 Ian Caulfield
// Copyright (c) 2003, 2008 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2009 Robert Swain ( rob opendot cl )
// Copyright (c) 2012-2013 Guillaume Martres
// Copyright (c) Stratos Contributors. Modified: MPEG-TS probe and packet-source adapter, TS-03.
// Derived from: jellyfin-ffmpeg/libavformat/mpegts.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/aacdec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/dvbsub_parser.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/h264_parser.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/hevc/parser.c @ 7250de8375a4

//! Conservative MPEG-TS probe for stable, seekable inputs.

pub(crate) mod video;

use crate::analysis::limits::{Budget, PROBESIZE, STREAM_ANALYZE_US_MPEG};
use crate::analysis::timings::pts::{self, EndPacket, EndScan};
use crate::analysis::timings::{self, StreamTimes};
use crate::analysis::{self, Packet, PacketSource, StreamSetup};
use crate::codec::CodecId;
use crate::malformed::{Error, Malformed, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::ts_demux::program::{StableTables, check_tail, inspect_head};
use crate::ts_demux::window::WindowPackets;
use crate::ts_demux::{self, StableProgram, TsPacket, TsStreamDemuxer};
use crate::{ts_descriptors, ts_stream_types};
use std::collections::VecDeque;

/// Physical bytes can exceed `probesize`, which counts parsed packet payloads after TS and PES framing.
const HEAD_BYTES: u64 = 8 * 1024 * 1024;
/// Larger caller budgets can scan more of an aligned TS through the streaming demuxer.
const STREAM_SCAN_BYTES: u64 = 256 * 1024 * 1024;
const STREAM_CHUNK_PACKETS: usize = 1024;
/// Start with a small read so normal audio files need only a fraction of probesize.
const FIRST_HEAD_BYTES: u64 = 64 * 1024;
/// `adts_aac_probe` gives a stream starting with three good frames the extension score plus one.
const MIN_PRIVATE_ADTS_FRAMES: i64 = 3;
const CLOCK: i64 = 90_000;
const TIME_BASE: (i64, i64) = (1, CLOCK);
const RATE_UNKNOWN: Rational = Rational { num: 0, den: 0 };
const UNSUPPORTED_FRAME: Error = Error::Unsupported("MPEG-TS audio frame or parameter change");
const UNSTABLE_TIME: Error = Error::Unsupported("MPEG-TS timestamp wrap, gap or missing timestamp");

pub(crate) fn detect(source: &mut dyn ByteSource) -> Result<Option<Container>> {
    let count = source.len().min(ts_demux::PACKET_SIZE_PROBE_BYTES as u64) as usize;
    let mut head = vec![0; count];
    source.read_exact_at(0, &mut head)?;
    Ok(ts_demux::detect_packet_size(&head).map(|size| Container::MpegTs {
        ts_id: 0,
        packet_size: size as u16,
    }))
}

/// FFmpeg's MPEG-TS probe sums the best aligned block score at each supported stride
/// (mpegts.c:3275–3307). Reject low-confidence results that could lose to another demuxer.
fn probe_score(data: &[u8]) -> Result<u32> {
    const MIN: usize = 2048;
    const MAX: usize = 1 << 20;
    for size in std::iter::successors(Some(MIN), |&size| (size < MAX).then_some(size * 2)) {
        let prefix = data.get(..size).unwrap_or(data);
        let count = prefix.len() / ts_demux::FEC_PACKET_SIZE;
        if count < 10 {
            break;
        }
        let mut total = 0;
        for block in (0..count).step_by(100) {
            let left = (count - block).min(100);
            let score = [
                ts_demux::TS_PACKET_SIZE,
                ts_demux::M2TS_PACKET_SIZE,
                ts_demux::FEC_PACKET_SIZE,
            ]
            .into_iter()
            .filter_map(|stride| {
                prefix
                    .get(block * stride..(block + left) * stride)
                    .map(|p| ts_demux::sync_score(p, stride, true))
            })
            .max()
            .unwrap_or(0);
            total += score;
        }
        let score = total * 10 / i32::try_from(count).map_err(|_| UNSUPPORTED_FRAME)?;
        if score > 6 {
            let base = if count == 10 { 50 } else { 100 };
            return u32::try_from(base + score - 10).map_err(|_| UNSUPPORTED_FRAME);
        }
        if prefix.len() < size || size == MAX {
            break;
        }
    }
    Err(Error::Unsupported("low MPEG-TS probe score"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct AudioFormat {
    pub(crate) rate: u32,
    pub(crate) channels: u32,
    pub(crate) layout: &'static str,
    pub(crate) samples: u32,
}

pub(crate) fn audio_frame(codec: &CodecId, bytes: &[u8]) -> Result<(AudioFormat, u32, u32)> {
    let fields = match codec {
        CodecId::Ac3 | CodecId::Eac3 => {
            let h = crate::ac3_header::parse(bytes)?;
            if (h.bitstream_id > 10) != (*codec == CodecId::Eac3)
                || h.frame_type.is_some_and(|kind| kind != 0)
                || h.substream_id.is_some_and(|id| id != 0)
                || h.num_blocks != 6
            {
                return Err(UNSUPPORTED_FRAME);
            }
            (
                h.sample_rate,
                h.channels,
                h.channel_layout().ok_or(UNSUPPORTED_FRAME)?,
                1536,
                h.frame_size,
                h.bit_rate,
            )
        }
        CodecId::Aac => {
            let h = crate::adts_header::parse(bytes)?;
            let layout = match h.channel_configuration {
                1 => "mono",
                2 => "stereo",
                6 => "5.1",
                _ => return Err(UNSUPPORTED_FRAME),
            };
            if h.object_type != 2 || !h.crc_absent || h.num_aac_frames != 1 || h.sample_rate < 32_000 {
                return Err(UNSUPPORTED_FRAME);
            }
            (
                h.sample_rate,
                u32::from(h.channel_configuration),
                layout,
                h.samples,
                h.frame_length,
                h.bit_rate,
            )
        }
        CodecId::Mp2 => {
            let h = crate::mpeg_audio_header::parse(bytes)?;
            if h.layer != 2 {
                return Err(UNSUPPORTED_FRAME);
            }
            (
                h.sample_rate,
                u32::from(h.channels),
                if h.channels == 1 { "mono" } else { "stereo" },
                u32::from(h.samples_per_frame),
                h.frame_size.ok_or(UNSUPPORTED_FRAME)?,
                h.bit_rate.ok_or(UNSUPPORTED_FRAME)?,
            )
        }
        _ => return Err(UNSUPPORTED_FRAME),
    };
    let (rate, channels, layout, samples, len, bit_rate) = fields;
    Ok((
        AudioFormat {
            rate,
            channels,
            layout,
            samples,
        },
        len,
        bit_rate,
    ))
}

struct Track {
    pid: u16,
    codec: CodecId,
    codec_tag: u32,
    descriptors: ts_descriptors::DescriptorInfo,
    audio: Option<AudioFormat>,
    video: Option<video::Video>,
    pending_video: Option<Packet>,
    pgs_size: Option<(u32, u32)>,
    bit_rate: i64,
    frames: i64,
    start: Option<i64>,
    prev_pts: Option<i64>,
}

impl Track {
    fn from_pmt(stream: &crate::ts_psi::PmtStream, program_registration: Option<[u8; 4]>) -> Result<Self> {
        let mapping = ts_stream_types::stream_info(stream.stream_type, program_registration);
        let registration = stream.registration.and_then(ts_stream_types::registration_info);
        let descriptors = ts_descriptors::parse(
            &stream.descriptors,
            stream.stream_type,
            mapping.is_none() || stream.stream_type == 0x06,
        )?;
        let name = descriptors
            .codec_override
            .map(|c| c.codec_name)
            .or_else(|| registration.or(mapping).map(|c| c.codec_name));
        let codec = match name {
            Some("ac3") => CodecId::Ac3,
            Some("eac3") => CodecId::Eac3,
            Some("aac") => CodecId::Aac,
            Some("mp2" | "mp3") if matches!(stream.stream_type, 3 | 4) => CodecId::Mp2,
            Some("h264") => CodecId::H264,
            Some("hevc") => CodecId::Hevc,
            Some("mpeg2video") => CodecId::Mpeg2Video,
            Some("hdmv_pgs_subtitle") => CodecId::HdmvPgs,
            Some("dvb_subtitle") if descriptors.subtitle_entries == 1 => CodecId::DvbSubtitle,
            Some("dvb_teletext") if descriptors.subtitle_entries > 0 => CodecId::DvbTeletext,
            // mpegts.c:956–957 requests probing on private PES with an unspecified codec.
            // Every packet of this candidate must still pass the AAC frame checks below.
            None if stream.stream_type == 0x06
                && stream.registration.is_none()
                && program_registration == Some(*b"HDMV")
                && (0x1100..=0x111f).contains(&stream.pid) =>
            {
                CodecId::Aac
            }
            Some("dvb_subtitle" | "dvb_teletext") => {
                return Err(Error::Unsupported(
                    "MPEG-TS subtitle descriptor outside the supported subset",
                ));
            }
            _ => return Err(Error::Unsupported("MPEG-TS stream type outside the supported subset")),
        };
        if descriptors.dispositions.clean_effects || descriptors.dispositions.descriptions {
            return Err(Error::Unsupported(
                "MPEG-TS audio disposition outside the supported subset",
            ));
        }
        let codec_tag = stream
            .registration
            .map_or(u32::from(stream.stream_type), u32::from_le_bytes);
        Ok(Self {
            pid: stream.pid,
            video: match codec {
                CodecId::H264 => Some(video::Video::new(video::Encoding::Avc)),
                CodecId::Hevc => Some(video::Video::new(video::Encoding::Hevc)),
                CodecId::Mpeg2Video => Some(video::Video::new(video::Encoding::Mpeg2)),
                _ => None,
            },
            pending_video: None,
            codec,
            codec_tag,
            descriptors,
            audio: None,
            pgs_size: None,
            bit_rate: 0,
            frames: 0,
            start: None,
            prev_pts: None,
        })
    }

    fn kind(&self) -> StreamKind {
        match self.codec {
            CodecId::H264 | CodecId::Hevc | CodecId::Mpeg2Video => StreamKind::Video,
            CodecId::DvbSubtitle | CodecId::DvbTeletext | CodecId::HdmvPgs => StreamKind::Subtitle,
            _ => StreamKind::Audio,
        }
    }

    fn pgs_packet_canvas(&self, data: &[u8]) -> Result<Option<(u32, u32)>> {
        let canvas = crate::subtitles::bitmap::pgs_canvas(data).ok_or(UNSUPPORTED_FRAME)?;
        if canvas.is_some() && self.pgs_size.is_some() && canvas != self.pgs_size {
            return Err(Error::Unsupported("MPEG-TS PGS subtitle changes canvas size"));
        }
        Ok(canvas)
    }

    fn subtitle_size(&self, data: &[u8]) -> Result<u64> {
        if self.codec == CodecId::HdmvPgs {
            self.pgs_packet_canvas(data)?;
            return Ok(data.len() as u64);
        }
        // DVB subtitle parser skips the data identifier, stream id and end marker.
        if self.codec == CodecId::DvbSubtitle && data.starts_with(&[0x20, 0]) && data.ends_with(&[0xff]) {
            let mut payload = data.get(2..data.len() - 1).ok_or(UNSUPPORTED_FRAME)?;
            let size = payload.len() as u64;
            while !payload.is_empty() {
                let Some((&[0x0f, _, _, _, hi, lo], body)) = payload.split_first_chunk::<6>() else {
                    return Err(Error::Unsupported("MPEG-TS DVB subtitle segment framing"));
                };
                payload = body
                    .get(usize::from(u16::from_be_bytes([hi, lo]))..)
                    .ok_or(Error::Unsupported("MPEG-TS incomplete DVB subtitle segment"))?;
            }
            return Ok(size);
        }
        Err(Error::Unsupported("MPEG-TS subtitle PES outside the supported subset"))
    }

    fn read_pes(&mut self, index: usize, pes: &ts_demux::TsPacket, output: &mut VecDeque<Packet>) -> Result<()> {
        let timestamp = pes
            .pts
            .and_then(|p| i64::try_from(p).ok())
            .filter(|&p| p < (1i64 << 33) - 60 * CLOCK)
            .ok_or(UNSTABLE_TIME)?;
        if self.kind() == StreamKind::Subtitle {
            let size = if self.codec == CodecId::HdmvPgs {
                self.pgs_size = self.pgs_packet_canvas(&pes.data)?.or(self.pgs_size);
                pes.data.len() as u64
            } else {
                self.subtitle_size(&pes.data)?
            };
            if pes.dts != pes.pts {
                return Err(UNSTABLE_TIME);
            }
            self.start.get_or_insert(timestamp);
            output.push_back(Packet {
                stream: index,
                size,
                dts: Some(timestamp),
                pts: Some(timestamp),
                duration: 0,
                params_known: self.codec != CodecId::HdmvPgs || self.pgs_size.is_some(),
            });
            return Ok(());
        }
        if let Some(video) = self.video.as_mut() {
            let dts = pes.dts.and_then(|dts| i64::try_from(dts).ok()).ok_or(UNSTABLE_TIME)?;
            let duration = video.feed(&pes.data, timestamp, dts)?;
            self.start = Some(self.start.map_or(timestamp, |start| start.min(timestamp)));
            let packet = Packet {
                stream: index,
                size: pes.data.len() as u64,
                dts: Some(dts),
                pts: Some(timestamp),
                duration,
                params_known: true,
            };
            // The Annex B parsers emit an access unit when the next AUD marks its end.
            // h264_parser.c:82–170 and hevc/parser.c:258–305.
            if matches!(self.codec, CodecId::H264 | CodecId::Hevc) {
                output.extend(self.pending_video.replace(packet));
            } else {
                output.push_back(packet);
            }
            return Ok(());
        }
        if pes.dts != pes.pts
            || self
                .prev_pts
                .is_some_and(|prev| timestamp <= prev || timestamp - prev > 60 * CLOCK)
        {
            return Err(UNSTABLE_TIME);
        }
        self.prev_pts = Some(timestamp);
        self.start.get_or_insert(timestamp);
        // The first AAC PES is parsed and queued before try_decode_frame discovers the
        // sample rate. Its packets therefore have no duration in find_stream_info.
        let needs_aac_sample_rate = self.codec == CodecId::Aac && self.audio.is_none();
        let mut bytes = pes.data.as_slice();
        let mut pts = timestamp;
        while !bytes.is_empty() {
            let (audio, len, bit_rate) = audio_frame(&self.codec, bytes)?;
            if len == 0 || self.audio.is_some_and(|prev| prev != audio) {
                return Err(UNSUPPORTED_FRAME);
            }
            let (frame, rest) = bytes.split_at_checked(len as usize).ok_or(UNSUPPORTED_FRAME)?;
            if matches!(self.codec, CodecId::Ac3 | CodecId::Eac3) && !crate::ac3_crc::frame_crc_ok(frame) {
                return Err(Error::Malformed(Malformed::new(
                    pes.pos,
                    "invalid MPEG-TS AC-3 frame CRC",
                )));
            }
            bytes = rest;
            self.audio = Some(audio);
            let duration = i64::from(audio.samples) * CLOCK / i64::from(audio.rate);
            // parse_packet queues every frame of a PES before analysis consumes the
            // first one. All those frames have already reached the parser's bitrate mean.
            self.record_bit_rate(bit_rate);
            output.push_back(Packet {
                stream: index,
                size: u64::from(len),
                dts: Some(pts),
                pts: Some(pts),
                duration: if needs_aac_sample_rate { 0 } else { duration },
                params_known: true,
            });
            pts = pts.checked_add(duration).ok_or(UNSTABLE_TIME)?;
        }
        Ok(())
    }

    fn record_bit_rate(&mut self, rate: u32) {
        self.frames += 1;
        // The parser averages AC-3 and ADTS. The E-AC-3 decoder supplies the first
        // frame's bit rate instead (aac_ac3_parser.c:164–167).
        if self.codec != CodecId::Eac3 || self.frames == 1 {
            self.bit_rate += (i64::from(rate) - self.bit_rate) / self.frames;
        }
    }

    fn pes_end(&self, stream: usize, pes: &ts_demux::TsPacket) -> Result<EndPacket> {
        let is_subtitle = self.kind() == StreamKind::Subtitle;
        let duration = if is_subtitle {
            0
        } else if let Some(video) = &self.video {
            video.end_packet_duration(&pes.data)?
        } else {
            let audio = self.audio.ok_or(UNSUPPORTED_FRAME)?;
            let (end_audio, _, _) = audio_frame(&self.codec, &pes.data)?;
            if audio != end_audio {
                return Err(UNSUPPORTED_FRAME);
            }
            // E-AC-3 has no frame duration when the end scan closes the parser.
            if self.codec == CodecId::Eac3 {
                0
            } else {
                i64::from(audio.samples) * CLOCK / i64::from(audio.rate)
            }
        };
        let pts = pes
            .pts
            .and_then(|pts| i64::try_from(pts).ok())
            .filter(|&pts| pts < (1i64 << 33) - 60 * CLOCK)
            .ok_or(UNSTABLE_TIME)?;
        if !is_subtitle && self.start.is_some_and(|start| pts < start) {
            return Err(UNSTABLE_TIME);
        }
        Ok(EndPacket {
            stream,
            size: if is_subtitle {
                self.subtitle_size(&pes.data)?
            } else {
                pes.data.len() as u64
            },
            pts: Some(pts),
            duration,
        })
    }

    fn stream(
        self,
        index: usize,
        time: StreamTimes,
        format: &timings::FormatTimes,
        complete: bool,
    ) -> Result<StreamInfo> {
        let kind = self.kind();
        if self.codec == CodecId::Aac && self.codec_tag == 0x06 && self.frames < MIN_PRIVATE_ADTS_FRAMES {
            return Err(Error::Unsupported(
                "M2TS private PES lacks a confirmed ADTS probe score",
            ));
        }
        if self.codec == CodecId::DvbSubtitle && time.start.is_none() {
            return Err(Error::Unsupported(
                "MPEG-TS DVB subtitle has no observed start timestamp",
            ));
        }
        if self.codec == CodecId::HdmvPgs && (self.pgs_size.is_none() || time.start.is_none()) {
            return Err(Error::Unsupported(
                "MPEG-TS PGS subtitle has no observed canvas or start",
            ));
        }
        let start = if kind == StreamKind::Subtitle && time.start.is_none() {
            format
                .start_us
                .map(|us| timings::rescale_q(us, (1, 1_000_000), TIME_BASE))
        } else {
            time.start
        };
        let duration = if kind == StreamKind::Subtitle && time.start.is_none() {
            format
                .duration_us
                .map(|us| timings::rescale_q(us, (1, 1_000_000), TIME_BASE))
        } else {
            time.duration
        }
        .and_then(|ticks| u64::try_from(ticks).ok());
        if kind != StreamKind::Subtitle && duration.is_none() {
            return Err(UNSTABLE_TIME);
        }
        let subtitle_extra = match self.codec {
            CodecId::DvbSubtitle => self.descriptors.subtitle_entries * 5,
            CodecId::DvbTeletext => self.descriptors.subtitle_entries * 2,
            _ => 0,
        };
        let audio = self.audio;
        let language = self.descriptors.language;
        let flags = self.descriptors.dispositions;
        let disposition = Disposition {
            hearing_impaired: flags.hearing_impaired,
            visual_impaired: flags.visual_impaired,
            ..Disposition::default()
        };
        let (profile, mime) = match self.codec {
            CodecId::Ac3 => (None, "ac-3"),
            CodecId::Eac3 => (None, "ec-3"),
            CodecId::Mp2 => (None, "mp4a.40.33"),
            CodecId::Aac => (Some("LC".to_owned()), "mp4a.40.2"),
            CodecId::H264
            | CodecId::Hevc
            | CodecId::Mpeg2Video
            | CodecId::DvbSubtitle
            | CodecId::DvbTeletext
            | CodecId::HdmvPgs => (None, ""),
            _ => return Err(UNSUPPORTED_FRAME),
        };
        let extra = StreamExtra {
            codec_long_name: crate::codec_long_name::long_name(&self.codec).unwrap_or_default(),
            mime_codec_string: mime.to_owned(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: audio.map(|_| "fltp"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: Some(u32::from(self.pid)),
            start_pts: start.and_then(|p| u64::try_from(p).ok()).ok_or(UNSTABLE_TIME)?,
            duration_ts: duration,
            extradata_size: subtitle_extra,
            audio_service_type: None,
        };
        let mut stream = StreamInfo {
            index,
            kind,
            codec: self.codec,
            profile,
            width: self.pgs_size.map(|(width, _)| width),
            height: self.pgs_size.map(|(_, height)| height),
            pix_fmt: None,
            sample_rate: audio.map(|format| format.rate),
            channels: audio.map(|format| format.channels),
            channel_layout: audio.map(|format| format.layout),
            level: None,
            bits_per_raw_sample: None,
            nal_length_size: None,
            codec_tag: self.codec_tag,
            r_frame_rate: Some(RATE_UNKNOWN),
            avg_frame_rate: Some(RATE_UNKNOWN),
            time_base: Rational {
                num: 1,
                den: CLOCK as u64,
            },
            duration: duration.map(|ticks| TimeValue::new(ticks, CLOCK as u32)),
            language,
            disposition,
            bit_rate: u64::try_from(self.bit_rate).ok(),
            nb_frames: None,
            tags: Vec::new(),
            tags_complete: true,
            side_data: Vec::new(),
            side_data_absent: true,
            ffprobe_extra: Some(extra),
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
        if let Some(video) = self.video {
            video.apply(&mut stream, complete)?;
        } else if kind == StreamKind::Audio && audio.is_none() {
            return Err(UNSUPPORTED_FRAME);
        }
        Ok(stream)
    }
}

trait AnalysisPes {
    fn next_pes(&mut self) -> Result<Option<TsPacket>>;
}

impl AnalysisPes for WindowPackets<'_> {
    fn next_pes(&mut self) -> Result<Option<TsPacket>> {
        Ok(self.next())
    }
}

/// A packet-aligned source for a custom budget, with persistent validation across the read windows.
struct StreamingPes<'a> {
    source: &'a mut dyn ByteSource,
    demux: TsStreamDemuxer,
    tables: StableTables<'a>,
    buffer: Vec<u8>,
    stride: usize,
    sync: usize,
    offset: u64,
    limit: u64,
}

impl<'a> StreamingPes<'a> {
    fn open(source: &'a mut dyn ByteSource, program: &'a StableProgram, stride: usize) -> Result<Self> {
        let sync = stride.saturating_sub(ts_demux::TS_PACKET_SIZE);
        if !matches!(stride, ts_demux::TS_PACKET_SIZE | ts_demux::M2TS_PACKET_SIZE) || program.sync != sync {
            return Err(Error::Unsupported(
                "MPEG-TS alignment outside the streaming -probesize or -analyzeduration path",
            ));
        }
        let limit = source.len().min(STREAM_SCAN_BYTES / stride as u64 * stride as u64);
        Ok(Self {
            source,
            demux: TsStreamDemuxer::new(),
            tables: StableTables::new(program),
            buffer: vec![0; stride * STREAM_CHUNK_PACKETS],
            stride,
            sync,
            offset: 0,
            limit,
        })
    }
}

impl AnalysisPes for StreamingPes<'_> {
    fn next_pes(&mut self) -> Result<Option<TsPacket>> {
        loop {
            if let Some(packet) = self.demux.next_packet()? {
                return Ok(Some(packet));
            }
            if self.offset == self.source.len() {
                return Ok(None);
            }
            if self.offset == self.limit {
                return Err(Error::Unsupported(
                    "MPEG-TS streaming scan did not reach -probesize or -analyzeduration",
                ));
            }
            let count = (self.limit - self.offset).min(self.buffer.len() as u64) as usize;
            let data = self.buffer.get_mut(..count).ok_or(UNSTABLE_TIME)?;
            self.source.read_exact_at(self.offset, data)?;
            self.tables.check(data, self.stride, self.sync, self.offset)?;
            self.demux.push(data)?;
            self.offset += count as u64;
            if self.offset == self.source.len() {
                self.demux.finish();
            }
        }
    }
}

struct AnalysisPackets<P> {
    setups: Vec<StreamSetup>,
    tracks: Vec<Track>,
    pes: P,
    ready: VecDeque<Packet>,
    flush_video: bool,
    first_packets: [Option<usize>; 2],
}

fn check_packet(pes: &ts_demux::TsPacket) -> Result<()> {
    if pes.corrupt {
        return Err(Error::Malformed(Malformed::new(pes.pos, "corrupt MPEG-TS packet")));
    }
    Ok(())
}

impl<P: AnalysisPes> PacketSource for AnalysisPackets<P> {
    fn format_name(&self) -> &'static str {
        "mpegts"
    }
    fn no_timestamps(&self) -> bool {
        false
    }
    fn no_header(&self) -> bool {
        true
    } // ffprobe sets scan_all_pmts=1 in open_input_file.
    fn streams(&self) -> &[StreamSetup] {
        &self.setups
    }
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let packet = loop {
            if let Some(packet) = self.ready.pop_front() {
                break Some(packet);
            }
            let Some(pes) = self.pes.next_pes()? else {
                if std::mem::take(&mut self.flush_video) {
                    self.ready
                        .extend(self.tracks.iter_mut().filter_map(|track| track.pending_video.take()));
                }
                break self.ready.pop_front();
            };
            check_packet(&pes)?;
            let (index, track) = self
                .tracks
                .iter_mut()
                .enumerate()
                .find(|(_, track)| track.pid == pes.pid)
                .ok_or(UNSUPPORTED_FRAME)?;
            track.read_pes(index, &pes, &mut self.ready)?;
        };
        if let Some(packet) = packet
            && let Some(slot) = self.first_packets.iter_mut().find(|slot| slot.is_none())
        {
            *slot = Some(packet.stream);
        }
        Ok(packet)
    }
}

struct PesEndScan<'a> {
    source: &'a mut dyn ByteSource,
    program: &'a StableProgram,
    tracks: &'a [Track],
    stride: usize,
    packets: std::vec::IntoIter<ts_demux::TsPacket>,
}

impl EndScan for PesEndScan<'_> {
    fn seek(&mut self, offset: u64) -> Result<()> {
        let first_sync = self.program.sync as u64;
        let stride = self.stride as u64;
        let start = if offset == 0 {
            first_sync
        } else {
            let skip = if self.stride == ts_demux::M2TS_PACKET_SIZE {
                4
            } else {
                0
            };
            let target = offset.saturating_add(skip);
            target
                .saturating_sub(first_sync)
                .div_ceil(stride)
                .checked_mul(stride)
                .and_then(|distance| first_sync.checked_add(distance))
                .ok_or(UNSTABLE_TIME)?
        };
        let remaining = self
            .source
            .len()
            .checked_sub(start)
            .filter(|bytes| *bytes <= pts::MAX_END_WINDOW)
            .ok_or(UNSTABLE_TIME)?;
        let bytes = usize::try_from(remaining).map_err(|_| UNSTABLE_TIME)?;
        // The caller starts at a 250 kB end window and doubles at most six times.
        let mut tail = vec![0; bytes];
        self.source.read_exact_at(start, &mut tail)?;
        check_tail(&tail, self.stride, 0, self.program)?;
        self.packets = WindowPackets::new(&tail, self.stride, start, self.program, true)?
            .collect::<Vec<_>>()
            .into_iter();
        Ok(())
    }

    fn next_packet(&mut self) -> Result<Option<EndPacket>> {
        let Some(pes) = self.packets.next() else {
            return Ok(None);
        };
        check_packet(&pes)?;
        let (index, track) = self
            .tracks
            .iter()
            .enumerate()
            .find(|(_, track)| track.pid == pes.pid)
            .ok_or(UNSUPPORTED_FRAME)?;
        track.pes_end(index, &pes).map(Some)
    }
}

struct Head {
    program: StableProgram,
    tracks: Vec<Track>,
    stride: usize,
    analysis: analysis::Analysis,
    first_packets: [Option<usize>; 2],
}

fn analyse_packets(
    program: &StableProgram,
    pes: impl AnalysisPes,
    eof: bool,
    budget: Budget,
) -> Result<(Vec<Track>, analysis::Analysis, [Option<usize>; 2])> {
    let tracks = program
        .pmt
        .streams
        .iter()
        .map(|s| Track::from_pmt(s, program.pmt.registration))
        .collect::<Result<Vec<_>>>()?;
    let setups = tracks
        .iter()
        .map(|track| StreamSetup {
            kind: track.kind(),
            time_base: TIME_BASE,
            full_raw: false,
            attached_pic: false,
            frame_rates_known: true,
            fps_frames: 0,
            avg_frame_rate: None,
        })
        .collect();
    let mut packets = AnalysisPackets {
        setups,
        tracks,
        pes,
        ready: VecDeque::new(),
        flush_video: eof,
        first_packets: [None; 2],
    };
    let analysis = analysis::run_with_budget(&mut packets, budget)?;
    // With this stream order the bounded probe can stop on a different AAC parser mean.
    if analysis.stop != analysis::Stop::Eof
        && packets
            .tracks
            .iter()
            .filter(|track| track.audio.is_some_and(|format| format.rate == 44_100))
            .skip_while(|track| !matches!(track.codec, CodecId::Ac3 | CodecId::Eac3))
            .any(|track| track.codec == CodecId::Aac)
    {
        return Err(Error::Unsupported(
            "MPEG-TS bounded AAC analysis after 44.1 kHz AC-3 or E-AC-3",
        ));
    }
    if (eof || analysis.stop != analysis::Stop::Eof)
        && analysis
            .streams
            .iter()
            .zip(&packets.setups)
            .any(|(stream, setup)| !stream.params_known && setup.kind != StreamKind::Subtitle)
    {
        return Err(Error::Unsupported(
            "MPEG-TS analysis left a stream without codec parameters",
        ));
    }
    Ok((packets.tracks, analysis, packets.first_packets))
}

fn head_program(bytes: &[u8], eof: bool) -> Result<(StableProgram, usize)> {
    let stride = ts_demux::detect_packet_size(bytes)
        .ok_or(Error::Malformed(Malformed::new(0, "MPEG-TS packet size not found")))?;
    Ok((inspect_head(bytes, stride, eof)?, stride))
}

fn analyse_head(bytes: &[u8], eof: bool, budget: Budget) -> Result<Option<Head>> {
    let (program, stride) = head_program(bytes, eof)?;
    let pes = WindowPackets::new(
        bytes.get(program.sync..).ok_or(UNSTABLE_TIME)?,
        stride,
        program.sync as u64,
        &program,
        eof,
    )?;
    let (tracks, analysis, first_packets) = analyse_packets(&program, pes, eof, budget)?;
    Ok((eof || analysis.stop != analysis::Stop::Eof).then_some(Head {
        program,
        tracks,
        stride,
        analysis,
        first_packets,
    }))
}

fn read_analysis_head(source: &mut dyn ByteSource, budget: Budget, bytes: &mut Vec<u8>) -> Result<Head> {
    let size = source.len();
    let mut limit = size.min(FIRST_HEAD_BYTES);
    if budget != Budget::default() && size > HEAD_BYTES {
        bytes.resize(limit as usize, 0);
        source.read_exact_at(0, bytes)?;
        let (program, stride) = head_program(bytes, false)?;
        let pes = StreamingPes::open(source, &program, stride)?;
        let (tracks, analysis, first_packets) = analyse_packets(&program, pes, true, budget)?;
        return Ok(Head {
            program,
            tracks,
            stride,
            analysis,
            first_packets,
        });
    }
    loop {
        if limit == 0 {
            return Err(UNSTABLE_TIME);
        }
        let previous = bytes.len();
        bytes.resize(limit as usize, 0);
        source.read_exact_at(previous as u64, bytes.get_mut(previous..).ok_or(UNSTABLE_TIME)?)?;
        if let Some(head) = analyse_head(bytes, limit == size, budget)? {
            return Ok(head);
        }
        let next = limit.saturating_mul(2).min(HEAD_BYTES).min(size);
        if next == limit {
            return Err(Error::Unsupported(
                "MPEG-TS head probe did not reach the analysis boundary",
            ));
        }
        limit = next;
    }
}

pub(crate) fn probe(source: &mut dyn ByteSource, budget: Budget) -> Result<ProbeResult> {
    probe_with_packet_prefix(source, budget).map(|(probe, _)| probe)
}

pub(crate) fn probe_with_packet_prefix(
    source: &mut dyn ByteSource,
    budget: Budget,
) -> Result<(ProbeResult, [Option<usize>; 2])> {
    if budget.probesize < PROBESIZE {
        return Err(Error::Unsupported("MPEG-TS analysis with -probesize below the default"));
    }
    if budget.analyzeduration != 0 && budget.analyzeduration < STREAM_ANALYZE_US_MPEG {
        return Err(Error::Unsupported(
            "MPEG-TS analysis with -analyzeduration below the stream default",
        ));
    }
    let size = source.len();
    let mut bytes = Vec::new();
    let Head {
        program,
        tracks,
        stride,
        analysis,
        first_packets,
    } = read_analysis_head(source, budget, &mut bytes)?;
    let container = Container::MpegTs {
        ts_id: program.transport_stream_id,
        packet_size: stride as u16,
    };
    let analyzed_ticks = analysis
        .streams
        .iter()
        .map(|s| s.codec_info_duration)
        .max()
        .unwrap_or(0);
    let mut times: Vec<_> = tracks
        .iter()
        .map(|s| StreamTimes {
            time_base: TIME_BASE,
            start: s.start,
            duration: None,
            bit_rate: s.bit_rate,
            text: s.kind() == StreamKind::Subtitle,
            video_with_packets: s.video.is_some(),
        })
        .collect();
    let mut end_scan = PesEndScan {
        source,
        program: &program,
        tracks: &tracks,
        stride,
        packets: Vec::new().into_iter(),
    };
    let format = pts::estimate_from_pts(&mut times, size, &mut end_scan)?;
    let streams = tracks
        .into_iter()
        .zip(times)
        .enumerate()
        .map(|(index, (track, time))| track.stream(index, time, &format, analysis.stop == analysis::Stop::Eof))
        .collect::<Result<Vec<_>>>()?;
    let probe = ProbeResult {
        format: FormatInfo {
            container,
            duration: format
                .duration_us
                .and_then(|d| u64::try_from(d).ok())
                .map(|d| TimeValue::new(d, 1_000_000)),
            bit_rate: u64::try_from(format.bit_rate).ok(),
            probe_score: Some(probe_score(&bytes)?),
            start_time: format
                .start_us
                .and_then(|d| u64::try_from(d).ok())
                .map(|d| TimeValue::new(d, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams,
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: analysis.read_size,
            micros: u64::try_from(timings::rescale(analyzed_ticks, 1_000_000, CLOCK)).unwrap_or(0),
        }),
    };
    Ok((probe, first_packets))
}
