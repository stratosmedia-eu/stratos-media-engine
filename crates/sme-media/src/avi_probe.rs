// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported AVI probe fields and codec private-data extraction, 2026-12-08.
// Derived from: ffmpeg/libavformat/avidec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/bsf/extract_extradata.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/h2645_parse.c @ 1041abdc962f

//! Native probe for indexed AVI. The index supplies packet positions and the demuxer's bitrate estimate. Codec
//! parameters come from the RIFF format header and the first nonempty packet of each stream.

use crate::analysis::{
    limits::FPS_FRAMES,
    timings::{self, StreamTimes},
};
use crate::codec::CodecId;
use crate::frame_rate::reduce;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::riff::{
    avi_header::{self, AviAudioFormat, AviStream},
    avi_index::{self, StreamIndex},
    info,
};
use crate::source::{ByteSource, read_loadable};
use crate::video_signal::{self, ContainerVideo, VideoSignal};

const MAX_AVI_STREAMS: usize = 2;
const MAX_HEADER_READ: u64 = 1024 * 1024;
const MAX_FIRST_PACKET: u32 = 1024 * 1024;
const MIN_VIDEO_RATE: u64 = 10;
const MAX_VIDEO_RATE: u64 = 120;
const RATIONAL_LIMIT: u64 = i32::MAX as u64;
const ZERO_RATE: Rational = Rational { num: 0, den: 0 };
const UNSUPPORTED: Error = Error::Unsupported("AVI stream layout or codec parameters outside the indexed probe");

/// Probes indexed MPEG-4 Part 2, Annex B AVC or MJPEG, and PCM, MP3 or AC-3 in AVI.
///
/// # Errors
///
/// Returns an error for unsupported codecs, incomplete indexes, inconsistent stream parameters, or failing reads.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let file_size = source.len();
    let head = read_loadable(source, 0, file_size.min(MAX_HEADER_READ))?;
    let header = avi_header::parse(&head)?;
    let streams = &header.streams;
    if !(1..=MAX_AVI_STREAMS).contains(&streams.len())
        || streams.len() != header.main.stream_count as usize
        || streams.iter().filter(|stream| stream.video.is_some()).count() > 1
        || streams.iter().filter(|stream| stream.audio.is_some()).count() > 1
    {
        return Err(UNSUPPORTED);
    }
    let (movi, _) = header.movi.ok_or(UNSUPPORTED)?;
    let entries = avi_index::read(source, &header)?;
    let mut index: Vec<_> = (0..streams.len()).map(|_| StreamIndex::default()).collect();
    let mut video_frames = 0;
    let mut needed = AnalysisNeeded { bytes: 0, micros: 0 };
    for entry in entries {
        let n = entry.stream()?;
        let stream = streams.get(n).ok_or(UNSUPPORTED)?;
        let stats = index.get_mut(n).ok_or(UNSUPPORTED)?;
        let size = u64::from(entry.size);
        let increment = if let Some(audio) = &stream.audio {
            if !entry.tag.ends_with(b"wb") || audio.block_align == 0 {
                return Err(UNSUPPORTED);
            }
            if stream.sample_size != 0 {
                size
            } else {
                size.div_ceil(u64::from(audio.block_align))
            }
        } else {
            if !entry.tag.ends_with(b"dc") && !entry.tag.ends_with(b"db") {
                return Err(UNSUPPORTED);
            }
            1
        };
        if size > 0 && (stats.first.is_none() || stream.video.is_some() && video_frames < FPS_FRAMES) {
            needed.bytes = needed.bytes.max(entry.at + 8 + size - movi);
            if stream.video.is_some() {
                video_frames += 1;
                let time = TimeValue {
                    ticks: video_frames,
                    time_base: stream_time_base(stream)?,
                };
                needed.micros = time.in_units(1_000_000).ok_or(UNSUPPORTED)?;
            }
        }
        stats.add(entry, increment);
    }
    let covered = avi_index::covers_file(&index, file_size);
    let mut streams = streams
        .iter()
        .zip(&index)
        .enumerate()
        .map(|(index, (header, stats))| read_stream(source, index, header, stats, covered))
        .collect::<Result<Vec<_>>>()?;
    let mut times: Vec<_> = streams
        .iter()
        .map(|stream| StreamTimes {
            time_base: (stream.time_base.num as i64, stream.time_base.den as i64),
            start: Some(0),
            duration: stream.duration.map(|duration| duration.ticks as i64),
            bit_rate: stream.bit_rate.unwrap_or(0) as i64,
            text: false,
            video_with_packets: stream.kind == StreamKind::Video,
        })
        .collect();
    let (_, timing) = timings::estimate(
        &mut times,
        Some(i64::try_from(file_size).map_err(|_| UNSUPPORTED)?),
        movi as i64,
    );
    for (stream, time) in streams.iter_mut().zip(times) {
        let duration = time.duration.and_then(|duration| u64::try_from(duration).ok());
        stream.duration = duration.map(|ticks| TimeValue {
            ticks,
            time_base: stream.time_base,
        });
        if let Some(extra) = &mut stream.ffprobe_extra {
            extra.duration_ts = duration;
        }
    }
    let duration = timing
        .duration_us
        .and_then(|d| u64::try_from(d).ok())
        .ok_or(UNSUPPORTED)?;
    let tags = info::convert_avi_keys(&header.tags);
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Avi,
            duration: Some(TimeValue::new(duration, 1_000_000)),
            bit_rate: u64::try_from(timing.bit_rate).ok().filter(|&rate| rate != 0),
            probe_score: Some(100),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: tags.entries,
            tags_complete: tags.complete,
            attachments_complete: true,
        },
        streams,
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(needed),
    })
}

fn stream_time_base(header: &AviStream) -> Result<Rational> {
    if header.scale == 0 || header.rate == 0 || header.start != 0 || header.length == 0 {
        return Err(UNSUPPORTED);
    }
    Ok(reduce(u64::from(header.scale), u64::from(header.rate), RATIONAL_LIMIT))
}

fn read_stream(
    source: &mut dyn ByteSource,
    index: usize,
    header: &AviStream,
    stats: &StreamIndex,
    covered: bool,
) -> Result<StreamInfo> {
    let time_base = stream_time_base(header)?;
    let first = stats
        .first
        .filter(|first| first.size <= MAX_FIRST_PACKET)
        .ok_or(UNSUPPORTED)?;
    let packet = read_loadable(source, first.at + 8, u64::from(first.size))?;
    let mut stream = StreamInfo {
        index,
        kind: StreamKind::Audio,
        codec: CodecId::PcmS16le,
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
        time_base,
        duration: None,
        language: None,
        disposition: Disposition::default(),
        bit_rate: stats.bit_rate(time_base, covered),
        nb_frames: Some(u64::from(header.length)),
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
        codec_private: header.private.clone(),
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
    if let Some(audio) = &header.audio {
        audio_fields(&mut stream, &mut extra, header, audio, stats, &packet)?;
    } else {
        if stats.units != u64::from(header.length) {
            return Err(UNSUPPORTED);
        }
        video_fields(&mut stream, &mut extra, header, &packet)?;
    }
    if header.sample_size == 0 {
        stream.duration = Some(TimeValue {
            ticks: u64::from(header.length),
            time_base,
        });
    }
    extra.codec_long_name = crate::codec_long_name::long_name(&stream.codec).ok_or(UNSUPPORTED)?;
    extra.extradata_size = stream.codec_private.len();
    stream.ffprobe_extra = Some(extra);
    Ok(stream)
}

fn audio_fields(
    stream: &mut StreamInfo,
    extra: &mut StreamExtra,
    header: &AviStream,
    audio: &AviAudioFormat,
    stats: &StreamIndex,
    packet: &[u8],
) -> Result<()> {
    stream.codec_tag = u32::from(audio.format_tag);
    stream.channels = Some(u32::from(audio.channels));
    stream.sample_rate = Some(audio.sample_rate);
    let rate = |samples| reduce(samples, u64::from(audio.sample_rate), RATIONAL_LIMIT);
    let bytes = u64::from(audio.block_align);
    if audio.channels == 0 || audio.sample_rate == 0 {
        return Err(UNSUPPORTED);
    }
    if audio.bit_rate > 0 {
        stream.bit_rate = Some(audio.bit_rate);
    }
    match (audio.codec_name, header.sample_size) {
        (Some("pcm_s16le"), size)
            if u64::from(size) == bytes
                && bytes == u64::from(audio.channels) * 2
                && stream.time_base == rate(1)
                && audio.bit_rate == u64::from(audio.sample_rate) * bytes * 8
                && stats.bytes == u64::from(header.length) * bytes
                && stream.codec_private.is_empty() =>
        {
            stream.codec = CodecId::PcmS16le;
            extra.sample_fmt = Some("s16");
            extra.bits_per_sample = 16;
        }
        (Some("mp3"), 0) => {
            let mp3 = crate::mpeg_audio_header::parse(packet)?;
            if mp3.layer != 3
                || u32::from(mp3.channels) != u32::from(audio.channels)
                || mp3.sample_rate != audio.sample_rate
                || mp3.frame_size != u32::try_from(packet.len()).ok()
                || stream.time_base != rate(u64::from(mp3.samples_per_frame))
                || stream.codec_private.len() != 12
                || stream.bit_rate.is_none()
            {
                return Err(UNSUPPORTED);
            }
            stream.codec = CodecId::Mp3;
            extra.sample_fmt = Some("fltp");
            stream.channel_layout = Some(if audio.channels == 1 { "mono" } else { "stereo" });
            extra.mime_codec_string = "mp4a.40.34".to_owned();
        }
        (Some("ac3"), 0) => {
            let ac3 = crate::ac3_header::parse(packet)?;
            if ac3.bitstream_id > 10
                || ac3.sample_rate != audio.sample_rate
                || ac3.channels != u32::from(audio.channels)
                || ac3.frame_size as usize != packet.len()
                || stream.time_base != rate(1536)
                || !stream.codec_private.is_empty()
                || audio.bit_rate != u64::from(ac3.bit_rate)
            {
                return Err(UNSUPPORTED);
            }
            stream.codec = CodecId::Ac3;
            extra.sample_fmt = Some("fltp");
            stream.channel_layout = Some(ac3.channel_layout().ok_or(UNSUPPORTED)?);
            extra.mime_codec_string = "ac-3".to_owned();
        }
        _ => return Err(UNSUPPORTED),
    }
    Ok(())
}

fn video_fields(stream: &mut StreamInfo, extra: &mut StreamExtra, header: &AviStream, packet: &[u8]) -> Result<()> {
    let video = header.video.ok_or(UNSUPPORTED)?;
    let width = u32::try_from(video.width).map_err(|_| UNSUPPORTED)?;
    let height = video.height;
    let Rational { num, den } = stream.time_base;
    if width == 0 || height == 0 || den < MIN_VIDEO_RATE * num || den > MAX_VIDEO_RATE * num {
        return Err(UNSUPPORTED);
    }
    let rate = Rational { num: den, den: num };
    let container = ContainerVideo {
        sample_aspect_ratio: header.aspect,
        ..ContainerVideo::default()
    };
    let signal = match &video.compression.to_le_bytes().map(|ch| ch.to_ascii_uppercase()) {
        b"FMP4" | b"XVID" | b"DIVX" | b"DX50" | b"MP4V" => mpeg4(stream, extra, packet, container, (width, height))?,
        b"H264" | b"X264" => avc(stream, extra, packet, container, (width, height))?,
        b"MJPG" => {
            let sof = crate::mjpeg_sof::parse(packet)?;
            if sof.profile != "Baseline" || !stream.codec_private.is_empty() {
                return Err(UNSUPPORTED);
            }
            stream.codec = CodecId::Mjpeg;
            stream.profile = Some(sof.profile.to_owned());
            stream.pix_fmt = Some(sof.pixel_format.to_owned());
            stream.level = Some(-99);
            stream.bits_per_raw_sample = Some(u32::from(sof.bits_per_sample));
            extra.has_b_frames = Some(0);
            extra.chroma_location = Some("center");
            let mut signal = video_signal::mjpeg(container, Some(&sof), width, height);
            signal.field_order = None;
            signal
        }
        _ => return Err(UNSUPPORTED),
    };
    if !signal.known {
        return Err(UNSUPPORTED);
    }
    stream.kind = StreamKind::Video;
    stream.codec_tag = video.compression;
    stream.width = Some(width);
    stream.height = Some(height);
    stream.r_frame_rate = Some(rate);
    stream.avg_frame_rate = Some(rate);
    stream.sample_aspect_ratio = signal.sample_aspect_ratio;
    stream.display_aspect_ratio = signal.display_aspect_ratio;
    stream.field_order = signal.field_order;
    stream.color_range = signal.color_range;
    stream.color_space = signal.color_space;
    stream.color_transfer = signal.color_transfer;
    stream.color_primaries = signal.color_primaries;
    extra.coded_size = Some((width, height));
    Ok(())
}

fn mpeg4(
    stream: &mut StreamInfo,
    extra: &mut StreamExtra,
    packet: &[u8],
    container: ContainerVideo,
    (width, height): (u32, u32),
) -> Result<VideoSignal> {
    if stream.codec_private.is_empty() {
        // `extract_extradata_mpeg4`: use the prefix before the first GOV or VOP start code.
        let end = packet
            .windows(4)
            .position(|code| matches!(code, [0, 0, 1, 0xb3 | 0xb6]))
            .ok_or(UNSUPPORTED)?;
        stream.codec_private = packet.get(..end).ok_or(UNSUPPORTED)?.to_vec();
    }
    let vol = crate::mpeg4_vol::parse(&stream.codec_private)?;
    if vol.shape != 0
        || vol.interlaced == Some(true)
        || vol.width.map(u32::from) != Some(width)
        || vol.height.map(u32::from) != Some(height)
        || stream.codec_private.windows(4).any(|bytes| bytes == b"DivX")
    {
        return Err(UNSUPPORTED);
    }
    stream.codec = CodecId::Mpeg4;
    stream.profile = vol.profile.and_then(crate::mpeg4_vol::profile_name).map(str::to_owned);
    stream.level = vol.level.map(i32::from);
    stream.pix_fmt = Some("yuv420p".to_owned());
    extra.has_b_frames = Some(u32::from(!vol.low_delay.ok_or(UNSUPPORTED)?));
    extra.mime_codec_string = "mp4v.20".to_owned();
    extra.chroma_location = Some("left");
    Ok(video_signal::mpeg4(container, Some(&vol), width, height))
}

fn avc(
    stream: &mut StreamInfo,
    extra: &mut StreamExtra,
    packet: &[u8],
    container: ContainerVideo,
    (width, height): (u32, u32),
) -> Result<VideoSignal> {
    let annexb = if stream.codec_private.is_empty() {
        packet
    } else {
        &stream.codec_private
    };
    let avcc = crate::avc_annexb::avcc_from_annexb(annexb)?;
    let config = crate::codec_config::parse_avc(&avcc).ok_or(UNSUPPORTED)?;
    let sps = crate::h264_sps::sps_of_avcc(&avcc).ok().flatten().ok_or(UNSUPPORTED)?;
    let vui = sps.vui.ok_or(UNSUPPORTED)?;
    if !sps.frame_mbs_only
        || vui.pic_struct_present
        || sps.display_size != (width, height)
        || (sps.mb_width * 16, sps.mb_height * 16) != (width, height)
    {
        return Err(UNSUPPORTED);
    }
    let (units, scale) = vui.timing.ok_or(UNSUPPORTED)?;
    if reduce(u64::from(units) * 2, u64::from(scale), RATIONAL_LIMIT) != stream.time_base {
        return Err(UNSUPPORTED);
    }
    stream.codec = CodecId::H264;
    stream.profile = Some(config.profile.ok_or(UNSUPPORTED)?.to_owned());
    stream.level = config.level;
    stream.pix_fmt = Some(config.pix_fmt.ok_or(UNSUPPORTED)?.to_owned());
    stream.bits_per_raw_sample = config.bits_per_raw_sample;
    stream.nal_length_size = Some(0);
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
    let [profile, constraints, level] = avcc.get(1..4).ok_or(UNSUPPORTED)? else {
        return Err(UNSUPPORTED);
    };
    extra.mime_codec_string = format!("avc1.{profile:02x}{constraints:02x}{level:02x}");
    if stream.codec_private.is_empty() {
        // The raw NAL range ends at the next three-byte start code, including any preceding zero byte.
        let starts = crate::avc_annexb::start_codes(packet);
        let mut parameter_sets = 0;
        for pair in starts.windows(2) {
            let &[(at, prefix), (next, next_prefix)] = pair else {
                return Err(UNSUPPORTED);
            };
            let nal = packet.get(at + prefix..next + next_prefix - 3).ok_or(UNSUPPORTED)?;
            if nal.first().is_some_and(|byte| matches!(byte & 31, 7 | 8)) {
                stream.codec_private.extend_from_slice(&[0, 0, 1]);
                stream.codec_private.extend_from_slice(nal);
                parameter_sets += 1;
            }
        }
        if parameter_sets != 2 {
            return Err(UNSUPPORTED);
        }
    }
    Ok(video_signal::h264(container, Some(sps), width, height))
}
