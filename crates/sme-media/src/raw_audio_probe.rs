// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: shared raw ADTS and DTS probe analysis, TS-02.
// Derived from: jellyfin-ffmpeg/libavformat/demux.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/aac_ac3_parser.c @ 7250de8375a4

//! Bounded frame analysis and bitrate-derived timing for raw ADTS AAC and DTS core files.

use crate::analysis::timings::{self, StreamTimes};
use crate::analysis::{self, Packet, PacketSource, StreamSetup};
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

pub(crate) const PROBE_SCORE: u32 = 51;
const MICROS: (i64, i64) = (1, 1_000_000);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct AudioShape {
    pub(crate) sample_rate: u32,
    pub(crate) channels: u32,
    pub(crate) layout: &'static str,
    pub(crate) samples: u32,
}

pub(crate) struct AudioFrame {
    pub(crate) shape: AudioShape,
    pub(crate) size: u32,
    pub(crate) bit_rate: u32,
}

pub(crate) struct RawAudioFormat {
    pub(crate) container: Container,
    pub(crate) codec: CodecId,
    pub(crate) clock: u32,
    pub(crate) profile: &'static str,
    pub(crate) mime_codec: &'static str,
    pub(crate) variable_rate: bool,
    pub(crate) min_frames: i64,
    pub(crate) read_frame: fn(&mut dyn ByteSource, u64) -> Result<AudioFrame>,
}

struct Frames<'a> {
    source: &'a mut dyn ByteSource,
    format: &'a RawAudioFormat,
    setups: [StreamSetup; 1],
    first: AudioFrame,
    offset: u64,
    count: i64,
    bit_rate: i64,
}

impl PacketSource for Frames<'_> {
    fn format_name(&self) -> &'static str {
        self.format.container.ffprobe_format_name()
    }

    fn no_timestamps(&self) -> bool {
        false
    }

    fn no_header(&self) -> bool {
        false
    }

    fn streams(&self) -> &[StreamSetup] {
        &self.setups
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        if self.offset == self.source.len() {
            return Ok(None);
        }
        let frame = (self.format.read_frame)(self.source, self.offset)?;
        let size = u64::from(frame.size);
        if frame.shape != self.first.shape
            || (!self.format.variable_rate && (frame.bit_rate != self.first.bit_rate || frame.size != self.first.size))
        {
            return Err(Error::Unsupported("raw audio parameters change within stream analysis"));
        }
        let Some(next) = self.offset.checked_add(size).filter(|&end| end <= self.source.len()) else {
            return Err(Error::Unsupported("a cut frame within raw audio stream analysis"));
        };
        self.offset = next;
        self.count += 1;
        // aac_ac3_parser.c:163–167 uses a signed division on each update, truncating towards zero.
        self.bit_rate += (i64::from(frame.bit_rate) - self.bit_rate) / self.count;
        let duration = timings::rescale(
            i64::from(frame.shape.samples),
            i64::from(self.format.clock),
            i64::from(frame.shape.sample_rate),
        );
        Ok(Some(Packet {
            stream: 0,
            size,
            dts: None,
            pts: None,
            duration,
            params_known: true,
        }))
    }
}

pub(crate) fn probe(source: &mut dyn ByteSource, format: RawAudioFormat) -> Result<ProbeResult> {
    let file_size = source.len();
    let size = i64::try_from(file_size).map_err(|_| Error::Unsupported("raw audio file size out of range"))?;
    let first = (format.read_frame)(source, 0)?;
    if !format.variable_rate && file_size % u64::from(first.size) != 0 {
        return Err(Error::Unsupported(
            "raw DTS is cut or contains data outside the core frames",
        ));
    }
    let time_base = (1, i64::from(format.clock));
    let mut frames = Frames {
        source,
        format: &format,
        setups: [StreamSetup {
            kind: StreamKind::Audio,
            time_base,
            full_raw: true,
            attached_pic: false,
            frame_rates_known: false,
            fps_frames: 0,
            avg_frame_rate: None,
        }],
        first,
        offset: 0,
        count: 0,
        bit_rate: 0,
    };
    let analysis = analysis::run(&mut frames)?;
    if frames.count < format.min_frames {
        return Err(Error::Unsupported("raw audio below the supported probe score"));
    }
    let first = frames.first.shape;
    let bit_rate = frames.bit_rate;
    let mut timing = [StreamTimes {
        time_base,
        start: format.container.has_start_time().then_some(0),
        duration: None,
        bit_rate,
        text: false,
        video_with_packets: false,
    }];
    let (_, estimate) = timings::estimate(&mut timing, Some(size), 0);
    let (Some(duration_ts), Some(duration_us)) = (
        timing[0].duration.and_then(|ts| u64::try_from(ts).ok()),
        estimate.duration_us.and_then(|us| u64::try_from(us).ok()),
    ) else {
        return Err(Error::Unsupported("raw audio duration could not be estimated"));
    };
    let codec_long_name = crate::codec_long_name::long_name(&format.codec).unwrap_or_default();
    let time_base_rational = Rational {
        num: 1,
        den: u64::from(format.clock),
    };
    let zero_rate = Some(Rational { num: 0, den: 0 });
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: format.codec,
        profile: Some(format.profile.to_owned()),
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(first.sample_rate),
        channels: Some(first.channels),
        channel_layout: Some(first.layout),
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: zero_rate,
        avg_frame_rate: zero_rate,
        time_base: time_base_rational,
        duration: Some(TimeValue::new(duration_ts, format.clock)),
        language: None,
        disposition: Disposition::default(),
        bit_rate: u64::try_from(bit_rate).ok(),
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name,
            mime_codec_string: format.mime_codec.to_owned(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("fltp"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(duration_ts),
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
    let analysed = analysis.streams.first().map_or(0, |stream| stream.codec_info_duration);
    Ok(ProbeResult {
        format: FormatInfo {
            container: format.container,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: u64::try_from(estimate.bit_rate).ok(),
            probe_score: Some(PROBE_SCORE),
            start_time: estimate
                .start_us
                .and_then(|us| u64::try_from(us).ok())
                .map(|us| TimeValue::new(us, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: analysis.read_size,
            micros: u64::try_from(timings::rescale_q(analysed, time_base, MICROS)).unwrap_or_default(),
        }),
    })
}
