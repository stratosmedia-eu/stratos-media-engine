// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 The FFmpeg Project
// Copyright (c) 2006 The FFmpeg Project
// Copyright (c) Stratos Contributors. Modified: ported FLV probe fields and packet timing, 2026-12-08.
// Derived from: ffmpeg/libavformat/flvdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/demux.c @ 1041abdc962f

//! Native FLV JSON probe for legacy AVC, AAC-LC and MP3. The bounded tag walk validates the file's end before using
//! its timestamp, and the shared stream analysis uses the same packet budgets as the reference.

use crate::analysis::{
    self, Packet, PacketSource, StreamSetup,
    limits::{Budget, FPS_FRAMES},
};
use crate::codec::CodecId;
use crate::flv_amf::{self, AmfValue};
use crate::flv_tag::{self, FlvTag};
use crate::frame_rate::reduce;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::{ByteSource, read_loadable};
use crate::tag_list::TagList;
use crate::video_signal::{self, ContainerVideo};

// `flv_probe` requires more than the data offset (9) plus 100 bytes.
pub(crate) const MIN_FILE_BYTES: u64 = 110;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CODEC_CONFIGURATION: usize = 64 * 1024;
const TAG_HEADER: usize = 11;
const AUDIO_TAG: u8 = 8;
const VIDEO_TAG: u8 = 9;
const SCRIPT_TAG: u8 = 18;
const MILLIS: (i64, i64) = (1, 1000);
const TIME_BASE: Rational = Rational { num: 1, den: 1000 };
const ZERO_RATE: Rational = Rational { num: 0, den: 0 };
const INT_MAX: u64 = i32::MAX as u64;
const UNSUPPORTED: Error = Error::Unsupported("FLV tag or codec parameters outside the native probe");
const METADATA: Error = Error::Unsupported("FLV metadata outside the native probe");

/// Probe a complete FLV with a stable AAC-LC, MP3 or H.264 stream configuration.
///
/// # Errors
///
/// Returns an error for a bounded read failure, an invalid tag or unsupported codec configuration.
pub fn probe(source: &mut dyn ByteSource, budget: Budget) -> Result<ProbeResult> {
    let len = source.len();
    if len > MAX_FILE_BYTES {
        return Err(Error::Unsupported("FLV file above the bounded tag-walk size"));
    }
    let data = read_loadable(source, 0, len)?;
    let (header, tags) = flv_tag::parse(&data)?;
    let flags = data.get(4).copied().ok_or(UNSUPPORTED)?;
    let live_marker = data
        .get(header.data_offset as usize + 40..)
        .is_some_and(|tail| tail.starts_with(b"NGINX RTMP"));
    if header.version != 1 || header.data_offset != 9 || flags & !5 != 0 || len < MIN_FILE_BYTES || live_marker {
        return Err(UNSUPPORTED);
    }
    let mut streams = Vec::new();
    let mut packets = Vec::new();
    let mut metadata = Metadata::default();
    let mut seen_script = false;
    for tag in &tags {
        let start = tag.file_offset + TAG_HEADER;
        let body = data.get(start..start + tag.data_size as usize).ok_or(UNSUPPORTED)?;
        if data.get(tag.file_offset) != Some(&tag.tag_type)
            || data.get(tag.file_offset + 8..start) != Some([0, 0, 0].as_slice())
        {
            return Err(UNSUPPORTED);
        }
        if tag.tag_type == SCRIPT_TAG {
            if seen_script || !streams.is_empty() || tag.timestamp_ms != 0 {
                return Err(METADATA);
            }
            metadata = Metadata::parse(body, start + body.len(), &tags)?;
            seen_script = true;
            continue;
        }
        let kind = match tag.tag_type {
            AUDIO_TAG => StreamKind::Audio,
            VIDEO_TAG => StreamKind::Video,
            _ => return Err(UNSUPPORTED),
        };
        let index = streams
            .iter()
            .position(|track: &Track| track.stream.kind == kind)
            .unwrap_or(streams.len());
        if index == streams.len() {
            streams.push(Track::new(index, kind, &metadata, tag, body)?);
        }
        let track = streams.get_mut(index).ok_or(UNSUPPORTED)?;
        if let Some(packet) = track.packet(tag, body)? {
            packets.push(packet);
        }
    }
    let has = |kind| streams.iter().any(|track| track.stream.kind == kind);
    if header.has_audio != has(StreamKind::Audio) || header.has_video != has(StreamKind::Video) || streams.is_empty() {
        return Err(UNSUPPORTED);
    }
    let setups = streams.iter().map(Track::setup).collect();
    let result = analysis::run_with_budget(
        &mut Packets {
            setups,
            packets: packets.iter(),
        },
        budget,
    )?;
    let streams = streams
        .into_iter()
        .zip(result.streams)
        .map(|(track, state)| track.finish(state, result.stop, &packets))
        .collect::<Result<Vec<_>>>()?;
    let start = streams
        .iter()
        .filter_map(|s| s.ffprobe_extra.as_ref().map(|extra| extra.start_pts))
        .min()
        .ok_or(UNSUPPORTED)?;
    let end = || {
        tags.iter()
            .rev()
            .find(|tag| tag.timestamp_ms != 0)
            .map(|tag| u64::from(tag.timestamp_ms) * 1000)
    };
    let duration = metadata.duration_us.or_else(end).ok_or(UNSUPPORTED)?;
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Flv,
            duration: Some(TimeValue::new(duration, 1_000_000)),
            bit_rate: Some((len as f64 * 8.0 * 1_000_000.0 / duration as f64) as u64),
            probe_score: Some(100),
            start_time: Some(TimeValue::new(start, 1000)),
            tags: metadata.tags.entries,
            tags_complete: metadata.tags.complete,
            attachments_complete: true,
        },
        streams,
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: None,
    })
}

#[derive(Default)]
struct Metadata {
    duration_us: Option<u64>,
    video_rate: Option<Rational>,
    video_bit_rate: Option<u64>,
    audio_bit_rate: Option<u64>,
    tags: TagList,
}

impl Metadata {
    fn parse(body: &[u8], end: usize, tags: &[FlvTag]) -> Result<Self> {
        let AmfValue::Object(fields) = flv_amf::parse_on_metadata(body)? else {
            return Err(METADATA);
        };
        let mut result = Self::default();
        for (key, value) in fields {
            if key.is_empty() || key.len() >= 256 || key.contains('\0') {
                return Err(METADATA);
            }
            let number = match value {
                AmfValue::Number(n) => Some(n),
                AmfValue::Boolean(b) => Some(f64::from(u8::from(b))),
                _ => None,
            };
            match key.as_str() {
                "duration" => result.duration_us = scaled_number(number, 1_000_000.0, i64::MAX as f64)?,
                "videodatarate" => result.video_bit_rate = scaled_number(number, 1024.0, f64::from(i32::MAX))?,
                "audiodatarate" => result.audio_bit_rate = scaled_number(number, 1024.0, f64::from(i32::MAX))?,
                "framerate" => {
                    if let Some(value) = number {
                        if !(1.0..=240.0).contains(&value) {
                            return Err(METADATA);
                        }
                        // `av_d2q` with max 1000. This binary scale represents the accepted FPS range exactly.
                        let scale = 1u64 << 52;
                        result.video_rate = Some(reduce((value * scale as f64) as u64, scale, 1000));
                    }
                }
                "filesize" | "width" | "height" | "videocodecid" | "audiocodecid" | "audiosamplerate"
                | "audiosamplesize" | "stereo" | "datastream" => (),
                "keyframes" => validate_keyframes(value, end, tags)?,
                _ => match value {
                    AmfValue::Number(n) if n.is_finite() => result.tags.set(&key, format!("{n:.0}")),
                    AmfValue::Boolean(b) => result.tags.set(&key, b.to_string()),
                    AmfValue::String(text)
                        if text.len() < 256
                            && !text.contains('\0')
                            && !text.starts_with("Open Broadcaster Software v0.")
                            && text != "MEGA"
                            && !text.starts_with("FlixEngine") =>
                    {
                        result.tags.set(&key, text)
                    }
                    _ => return Err(METADATA),
                },
            }
        }
        Ok(result)
    }
}

fn scaled_number(number: Option<f64>, scale: f64, limit: f64) -> Result<Option<u64>> {
    let Some(value) = number else { return Ok(None) };
    let value = value * scale;
    if !value.is_finite() || !(0.0..limit).contains(&value) {
        return Err(METADATA);
    }
    Ok(Some(value as u64).filter(|&value| value != 0))
}

fn validate_keyframes(value: AmfValue, end: usize, tags: &[FlvTag]) -> Result<()> {
    let (Some(AmfValue::Array(times)), Some(AmfValue::Array(positions))) =
        (value.get("times"), value.get("filepositions"))
    else {
        return Err(METADATA);
    };
    if times.len() <= 1 || times.len() != positions.len() {
        return Err(METADATA);
    }
    for (time, position) in times.iter().zip(positions) {
        let (AmfValue::Number(time), AmfValue::Number(position)) = (time, position) else {
            return Err(METADATA);
        };
        if !time.is_finite() || !position.is_finite() || *time < 0.0 || *position < end as f64 {
            return Err(METADATA);
        }
        let index = tags
            .binary_search_by_key(&(*position as usize), |tag| tag.file_offset)
            .map_err(|_| METADATA)?;
        let tag = tags.get(index).ok_or(METADATA)?;
        if tag
            .video
            .is_none_or(|video| video.frame_type != 1 || video.avc_packet_type != Some(1))
            || (f64::from(tag.timestamp_ms) - *time * 1000.0).abs() > 2.0
        {
            return Err(METADATA);
        }
    }
    Ok(())
}

struct Track {
    stream: StreamInfo,
    packet_duration: i64,
    codec_rate: Option<Rational>,
    first_pts: Option<i64>,
    last_dts: Option<i64>,
    mp3_rate: Option<u32>,
}

impl Track {
    fn new(index: usize, kind: StreamKind, info: &Metadata, tag: &FlvTag, body: &[u8]) -> Result<Self> {
        let mut stream = StreamInfo {
            index,
            kind,
            codec: CodecId::H264,
            profile: None,
            width: None,
            height: None,
            pix_fmt: None,
            sample_rate: None,
            channels: None,
            channel_layout: None,
            level: None,
            bits_per_raw_sample: None,
            nal_length_size: None,
            codec_tag: 0,
            r_frame_rate: Some(ZERO_RATE),
            avg_frame_rate: Some(ZERO_RATE),
            time_base: TIME_BASE,
            duration: None,
            language: None,
            disposition: Disposition::default(),
            bit_rate: None,
            nb_frames: None,
            tags: Vec::new(),
            tags_complete: true,
            side_data: Vec::new(),
            side_data_absent: true,
            ffprobe_extra: None,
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
        let mut extra = StreamExtra {
            codec_long_name: "",
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: None,
            extradata_size: 0,
            audio_service_type: None,
        };
        let (packet_duration, codec_rate, mp3_rate) = if kind == StreamKind::Video {
            let rate = configure_avc(&mut stream, &mut extra, info, tag, body)?;
            ((rate.den * 1000 / rate.num) as i64, Some(rate), None)
        } else {
            let (samples, mp3_rate) = configure_audio(&mut stream, &mut extra, info, tag, body)?;
            let sample_rate = stream.sample_rate.filter(|&value| value != 0).ok_or(UNSUPPORTED)?;
            (i64::from(samples) * 1000 / i64::from(sample_rate), None, mp3_rate)
        };
        extra.codec_long_name = crate::codec_long_name::long_name(&stream.codec).ok_or(UNSUPPORTED)?;
        extra.extradata_size = stream.codec_private.len();
        stream.ffprobe_extra = Some(extra);
        Ok(Self {
            stream,
            packet_duration,
            codec_rate,
            first_pts: None,
            last_dts: None,
            mp3_rate,
        })
    }

    fn setup(&self) -> StreamSetup {
        StreamSetup {
            kind: self.stream.kind,
            time_base: MILLIS,
            full_raw: false,
            attached_pic: false,
            frame_rates_known: false,
            fps_frames: FPS_FRAMES * 2,
            avg_frame_rate: self
                .stream
                .avg_frame_rate
                .filter(|rate| rate.den != 0)
                .map(|rate| (rate.num as i64, rate.den as i64)),
        }
    }

    fn packet(&mut self, tag: &FlvTag, body: &[u8]) -> Result<Option<Packet>> {
        let dts = i64::from(tag.timestamp_ms);
        if dts > i64::from(i32::MAX) {
            return Err(UNSUPPORTED);
        }
        let pts = match self.stream.codec {
            CodecId::H264 => {
                let flags = tag.video.ok_or(UNSUPPORTED)?;
                if flags.codec_id != 7 || !matches!(flags.frame_type, 1 | 2) {
                    return Err(UNSUPPORTED);
                }
                match flags.avc_packet_type {
                    Some(0)
                        if body.get(5..) == Some(self.stream.codec_private.as_slice()) && self.first_pts.is_none() =>
                    {
                        return Ok(None);
                    }
                    Some(2) if body.len() == 5 => return Ok(None),
                    Some(1) => (),
                    _ => return Err(UNSUPPORTED),
                }
                let Some(&[a, b, c]) = body.get(2..5) else {
                    return Err(UNSUPPORTED);
                };
                let size = self.stream.nal_length_size.ok_or(UNSUPPORTED)? as usize;
                if !body
                    .get(5..)
                    .is_some_and(|packet| crate::nal_split::splits(packet, size))
                {
                    return Err(UNSUPPORTED);
                }
                let cts = i64::from(u32::from_be_bytes([0, a, b, c]));
                if cts > 15 * 60 * 1000 || self.first_pts.is_none() && flags.frame_type != 1 {
                    return Err(UNSUPPORTED);
                }
                dts + cts
            }
            CodecId::Aac => {
                let flags = tag.audio.ok_or(UNSUPPORTED)?;
                if flags.codec_id != 10 {
                    return Err(UNSUPPORTED);
                }
                match flags.aac_packet_type {
                    Some(0)
                        if body.get(2..) == Some(self.stream.codec_private.as_slice()) && self.first_pts.is_none() =>
                    {
                        return Ok(None);
                    }
                    Some(1) => dts,
                    _ => return Err(UNSUPPORTED),
                }
            }
            CodecId::Mp3 => {
                let flags = tag.audio.ok_or(UNSUPPORTED)?;
                let frame = mp3_frame(tag, body)?;
                if !matches!(flags.codec_id, 2 | 14)
                    || Some(frame.sample_rate) != self.stream.sample_rate
                    || Some(u32::from(frame.channels)) != self.stream.channels
                    || frame.bit_rate != self.mp3_rate
                {
                    return Err(UNSUPPORTED);
                }
                dts
            }
            _ => return Err(UNSUPPORTED),
        };
        if self.last_dts.is_some_and(|last| dts <= last) || self.first_pts.is_some_and(|first| pts < first) {
            return Err(UNSUPPORTED);
        }
        let size = tag.packet_size.filter(|&bytes| bytes != 0).ok_or(UNSUPPORTED)?;
        self.first_pts.get_or_insert(pts);
        self.last_dts = Some(dts);
        Ok(Some(Packet {
            stream: self.stream.index,
            size: u64::from(size),
            dts: Some(dts),
            pts: Some(pts),
            duration: self.packet_duration,
            params_known: true,
        }))
    }

    fn finish(mut self, state: analysis::StreamState, stop: analysis::Stop, packets: &[Packet]) -> Result<StreamInfo> {
        if !state.params_known {
            return Err(Error::Unsupported(
                "FLV analysis did not reach a packet for every stream",
            ));
        }
        let extra = self.stream.ffprobe_extra.as_mut().ok_or(UNSUPPORTED)?;
        extra.start_pts = u64::try_from(self.first_pts.ok_or(UNSUPPORTED)?).map_err(|_| UNSUPPORTED)?;
        if let Some(rate) = self.codec_rate {
            if matches!(stop, analysis::Stop::Probesize | analysis::Stop::AnalyzeDuration { .. })
                && state.frames <= u64::from(extra.has_b_frames.unwrap_or(0))
            {
                return Err(Error::Unsupported(
                    "FLV analysis stopped before reordered video could report field order",
                ));
            }
            let dts = packets
                .iter()
                .filter(|packet| packet.stream == self.stream.index)
                .take(state.frames as usize)
                .filter_map(|packet| packet.dts);
            let (real, average) =
                crate::rfps::flv_rates(dts, state.codec_info_duration, state.codec_info_duration_fields);
            self.stream.r_frame_rate = Some(real.unwrap_or_else(|| reduce(2 * rate.num, rate.den, INT_MAX)));
            if self.stream.avg_frame_rate == Some(ZERO_RATE) {
                self.stream.avg_frame_rate = average.or(Some(ZERO_RATE));
            }
        }
        Ok(self.stream)
    }
}

fn configure_avc(
    stream: &mut StreamInfo,
    extra: &mut StreamExtra,
    info: &Metadata,
    tag: &FlvTag,
    body: &[u8],
) -> Result<Rational> {
    let flags = tag.video.ok_or(UNSUPPORTED)?;
    if flags.codec_id != 7 || flags.frame_type != 1 || flags.avc_packet_type != Some(0) {
        return Err(UNSUPPORTED);
    }
    let avcc = body
        .get(5..)
        .filter(|bytes| bytes.len() <= MAX_CODEC_CONFIGURATION)
        .ok_or(UNSUPPORTED)?;
    let config = crate::codec_config::parse_avc(avcc).ok_or(UNSUPPORTED)?;
    let sps = crate::h264_sps::sps_of_avcc(avcc).ok().flatten().ok_or(UNSUPPORTED)?;
    let vui = sps.vui.ok_or(UNSUPPORTED)?;
    let (units, scale) = vui.timing.ok_or(UNSUPPORTED)?;
    if !sps.frame_mbs_only || vui.pic_struct_present || config.pix_fmt != Some("yuv420p") || units == 0 || scale == 0 {
        return Err(UNSUPPORTED);
    }
    let (width, height) = sps.display_size;
    let signal = video_signal::h264(ContainerVideo::default(), Some(sps), width, height);
    if !signal.known {
        return Err(UNSUPPORTED);
    }
    stream.codec_private = avcc.to_vec();
    stream.profile = Some(config.profile.ok_or(UNSUPPORTED)?.to_owned());
    stream.level = config.level;
    stream.width = Some(width);
    stream.height = Some(height);
    stream.pix_fmt = config.pix_fmt.map(str::to_owned);
    stream.bits_per_raw_sample = config.bits_per_raw_sample;
    stream.nal_length_size = config.nal_length_size;
    stream.bit_rate = info.video_bit_rate;
    stream.avg_frame_rate = info.video_rate.or(Some(ZERO_RATE));
    stream.sample_aspect_ratio = signal.sample_aspect_ratio;
    stream.display_aspect_ratio = signal.display_aspect_ratio;
    stream.field_order = signal.field_order;
    stream.color_range = signal.color_range;
    stream.color_space = signal.color_space;
    stream.color_transfer = signal.color_transfer;
    stream.color_primaries = signal.color_primaries;
    extra.coded_size = Some((width, height));
    extra.has_b_frames = Some(vui.num_reorder_frames.ok_or(UNSUPPORTED)?);
    extra.chroma_location = [
        None,
        Some("left"),
        Some("center"),
        Some("topleft"),
        Some("top"),
        Some("bottomleft"),
        Some("bottom"),
    ]
    .get(usize::from(vui.chroma_location))
    .copied()
    .ok_or(UNSUPPORTED)?;
    let Some(&[profile, constraints, level]) = avcc.get(1..4) else {
        return Err(UNSUPPORTED);
    };
    extra.mime_codec_string = format!("avc1.{profile:02x}{constraints:02x}{level:02x}");
    Ok(reduce(u64::from(scale), u64::from(units) * 2, INT_MAX))
}

fn configure_audio(
    stream: &mut StreamInfo,
    extra: &mut StreamExtra,
    info: &Metadata,
    tag: &FlvTag,
    body: &[u8],
) -> Result<(u16, Option<u32>)> {
    let flags = tag.audio.ok_or(UNSUPPORTED)?;
    extra.sample_fmt = Some("fltp");
    stream.bit_rate = info.audio_bit_rate;
    match (flags.codec_id, flags.aac_packet_type) {
        (10, Some(0)) => {
            let config = body
                .get(2..)
                .filter(|bytes| bytes.len() <= MAX_CODEC_CONFIGURATION)
                .ok_or(UNSUPPORTED)?;
            let asc = crate::mpeg4audio::parse(config)?;
            if asc.object_type != 2
                || asc.sbr == Some(true)
                || asc.ps == Some(true)
                || asc.frame_length_short != Some(false)
            {
                return Err(UNSUPPORTED);
            }
            stream.codec = CodecId::Aac;
            stream.profile = Some("LC".to_owned());
            stream.sample_rate = Some(asc.sample_rate);
            stream.channels = Some(asc.channels);
            stream.channel_layout = Some(crate::mpeg4audio::ffprobe_layout(config).ok_or(UNSUPPORTED)?);
            stream.codec_private = config.to_vec();
            extra.mime_codec_string = "mp4a.40.2".to_owned();
            Ok((1024, None))
        }
        (2 | 14, None) => {
            let frame = mp3_frame(tag, body)?;
            let rate = frame.bit_rate.ok_or(UNSUPPORTED)?;
            stream.codec = CodecId::Mp3;
            stream.sample_rate = Some(frame.sample_rate);
            stream.channels = Some(u32::from(frame.channels));
            stream.channel_layout = Some(if frame.channels == 1 { "mono" } else { "stereo" });
            stream.bit_rate = Some(u64::from(rate));
            extra.mime_codec_string = "mp4a.40.34".to_owned();
            Ok((frame.samples_per_frame, Some(rate)))
        }
        _ => Err(UNSUPPORTED),
    }
}

fn mp3_frame(tag: &FlvTag, body: &[u8]) -> Result<crate::mpeg_audio_header::MpegAudioHeader> {
    let frame = crate::mpeg_audio_header::parse(body.get(1..).ok_or(UNSUPPORTED)?)?;
    if frame.layer != 3 || frame.frame_size != tag.packet_size || frame.frame_size.is_none() {
        return Err(UNSUPPORTED);
    }
    Ok(frame)
}

struct Packets<'a> {
    setups: Vec<StreamSetup>,
    packets: std::slice::Iter<'a, Packet>,
}

impl PacketSource for Packets<'_> {
    fn format_name(&self) -> &'static str {
        "flv"
    }
    fn no_timestamps(&self) -> bool {
        false
    }
    fn no_header(&self) -> bool {
        self.setups.len() == 1
    }
    fn streams(&self) -> &[StreamSetup] {
        &self.setups
    }
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        Ok(self.packets.next().copied())
    }
}
