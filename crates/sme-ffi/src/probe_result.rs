// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The probe across the C ABI: `sme_probe_open` runs `sme_media::probe` over a caller's stream or memory and
//! keeps the [`ProbeResult`] behind an `sme_probe_t` handle; getters copy fixed-size facts into `sme_format_info_t` /
//! `sme_stream_info_t` and text or bytes in the `sme_hello` pattern. No unsafe code here: the exports in `lib.rs` do
//! the pointer work.
//!
//! **Why a handle with getters, not one big struct:** the model has text (codec name, language, profile) and bytes
//! (codec private data) of any length, and grows with PROBE-02/03. Fixed structs carry the numbers (fields only added
//! at the end, with an ABI bump); everything of variable length goes through one copy function with a field id, so
//! a new text field is a new constant, not a new export.

use sme_media::probe::{Container, ProbeResult, StreamInfo, StreamKind, TimeValue};
use sme_media::source::ByteSource;
use sme_media::{Error, probe};

use crate::{
    SME_CONTAINER_MATROSKA, SME_CONTAINER_MP4, SME_CONTAINER_UNKNOWN, SME_ERR_MALFORMED, SME_ERR_UNSUPPORTED,
    SME_FORMAT_HAS_BIT_RATE, SME_FORMAT_HAS_DURATION, SME_STREAM_DEFAULT, SME_STREAM_FIELD_CHANNEL_LAYOUT,
    SME_STREAM_FIELD_CODEC_NAME, SME_STREAM_FIELD_CODEC_PRIVATE, SME_STREAM_FIELD_LANGUAGE, SME_STREAM_FIELD_PIX_FMT,
    SME_STREAM_FIELD_PROFILE, SME_STREAM_FORCED, SME_STREAM_HAS_DURATION, SME_STREAM_KIND_ATTACHMENT,
    SME_STREAM_KIND_AUDIO, SME_STREAM_KIND_DATA, SME_STREAM_KIND_SUBTITLE, SME_STREAM_KIND_VIDEO,
};

/// `sme_format_info_t`: container-level facts. Fields are only ever added at the end, with an ABI bump.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SmeFormatInfo {
    /// One of the `SME_CONTAINER_*` values.
    pub container: u32,
    /// Number of streams; valid indexes for the stream getters are `0..stream_count`.
    pub stream_count: u32,
    /// `SME_FORMAT_HAS_*` bits: which of the optional fields below are set.
    pub flags: u32,
    /// Always 0; keeps the 64-bit fields 8-byte aligned in every language's layout.
    pub reserved: u32,
    /// Duration as `ticks` of `num/den` seconds (exact; with `SME_FORMAT_HAS_DURATION`).
    pub duration_ticks: u64,
    /// Numerator of the duration's time base.
    pub duration_time_base_num: u64,
    /// Denominator of the duration's time base.
    pub duration_time_base_den: u64,
    /// Duration in milliseconds, rounded to the nearest.
    pub duration_ms: u64,
    /// Average bits per second (with `SME_FORMAT_HAS_BIT_RATE`).
    pub bit_rate: u64,
}

/// `sme_stream_info_t`: the numbers of one stream. Fields are only ever added at the end, with an ABI bump.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SmeStreamInfo {
    /// Position of the stream in the file (ffprobe's `index`).
    pub index: u32,
    /// One of the `SME_STREAM_KIND_*` values.
    pub kind: u32,
    /// `SME_STREAM_*` bits: duration present, default, forced.
    pub flags: u32,
    /// Width in pixels (video; 0 when unknown).
    pub width: u32,
    /// Height in pixels (video; 0 when unknown).
    pub height: u32,
    /// Samples per second (audio; 0 when unknown).
    pub sample_rate: u32,
    /// Channel count (audio; 0 when unknown).
    pub channels: u32,
    /// Always 0; alignment.
    pub reserved: u32,
    /// Numerator of the stream's time base (its timestamps' unit).
    pub time_base_num: u64,
    /// Denominator of the stream's time base.
    pub time_base_den: u64,
    /// Duration as `ticks` of `duration_time_base_num/den` seconds (with `SME_STREAM_HAS_DURATION`); MP4 states it in
    /// the movie's time base, which may differ from the stream's.
    pub duration_ticks: u64,
    /// Numerator of the duration's time base.
    pub duration_time_base_num: u64,
    /// Denominator of the duration's time base.
    pub duration_time_base_den: u64,
    /// Duration in milliseconds, rounded to the nearest.
    pub duration_ms: u64,
}

/// What a probe handle owns: the result, copied out of the input (no pointer into the caller's data is kept).
pub(crate) struct ProbeData {
    result: ProbeResult,
}

/// Why `sme_probe_open` gave no handle: the status, the malformed offset when there is one, and a short text.
pub(crate) struct OpenFailure {
    pub(crate) status: i32,
    pub(crate) offset: Option<u64>,
    pub(crate) text: String,
}

/// Probes `source`; an I/O error keeps the stream's own status (`SME_ERR_IO`, `SME_ERR_CANCELLED`).
pub(crate) fn open(source: &mut dyn ByteSource) -> Result<ProbeData, OpenFailure> {
    match probe(source) {
        Ok(result) => Ok(ProbeData { result }),
        Err(Error::Malformed(malformed)) => Err(OpenFailure {
            status: SME_ERR_MALFORMED,
            offset: Some(malformed.offset),
            text: malformed.to_string(),
        }),
        Err(error @ Error::Unsupported(_)) => Err(OpenFailure {
            status: SME_ERR_UNSUPPORTED,
            offset: None,
            text: error.to_string(),
        }),
        Err(Error::Io(error)) => {
            let (status, text) = crate::stream::status_of(&error);
            Err(OpenFailure {
                status,
                offset: None,
                text,
            })
        }
    }
}

fn container_code(container: Container) -> u32 {
    match container {
        Container::Mp4 => SME_CONTAINER_MP4,
        Container::Matroska => SME_CONTAINER_MATROSKA,
        _ => SME_CONTAINER_UNKNOWN,
    }
}

fn kind_code(kind: StreamKind) -> u32 {
    match kind {
        StreamKind::Video => SME_STREAM_KIND_VIDEO,
        StreamKind::Audio => SME_STREAM_KIND_AUDIO,
        StreamKind::Subtitle => SME_STREAM_KIND_SUBTITLE,
        StreamKind::Attachment => SME_STREAM_KIND_ATTACHMENT,
        StreamKind::Data => SME_STREAM_KIND_DATA,
    }
}

/// `(ticks, num, den, ms)` of a duration, zeros when absent.
fn time_parts(value: Option<TimeValue>) -> (u64, u64, u64, u64) {
    value.map_or((0, 0, 0, 0), |v| {
        (
            v.ticks,
            v.time_base.num,
            v.time_base.den,
            v.millis().unwrap_or(u64::MAX),
        )
    })
}

impl ProbeData {
    /// The format struct.
    pub(crate) fn format(&self) -> SmeFormatInfo {
        let format = &self.result.format;
        let (duration_ticks, duration_time_base_num, duration_time_base_den, duration_ms) = time_parts(format.duration);
        let mut flags = 0;
        if format.duration.is_some() {
            flags |= SME_FORMAT_HAS_DURATION;
        }
        if format.bit_rate.is_some() {
            flags |= SME_FORMAT_HAS_BIT_RATE;
        }
        SmeFormatInfo {
            container: container_code(format.container),
            // At most MAX_TRACKS streams (sme-media's limit), so this always fits.
            stream_count: u32::try_from(self.result.streams.len()).unwrap_or(u32::MAX),
            flags,
            reserved: 0,
            duration_ticks,
            duration_time_base_num,
            duration_time_base_den,
            duration_ms,
            bit_rate: format.bit_rate.unwrap_or(0),
        }
    }

    /// ffprobe's `format_name`.
    pub(crate) fn format_name(&self) -> &'static str {
        self.result.format.format_name()
    }

    fn stream(&self, index: u32) -> Option<&StreamInfo> {
        self.result.streams.get(usize::try_from(index).ok()?)
    }

    /// The stream struct; `None` for an index out of range.
    pub(crate) fn stream_info(&self, index: u32) -> Option<SmeStreamInfo> {
        let stream = self.stream(index)?;
        let (duration_ticks, duration_time_base_num, duration_time_base_den, duration_ms) = time_parts(stream.duration);
        let mut flags = 0;
        if stream.duration.is_some() {
            flags |= SME_STREAM_HAS_DURATION;
        }
        if stream.disposition.default {
            flags |= SME_STREAM_DEFAULT;
        }
        let d = stream.disposition;
        for (set, bit) in [
            (d.forced, SME_STREAM_FORCED),
            (d.hearing_impaired, crate::SME_STREAM_HEARING_IMPAIRED),
            (d.visual_impaired, crate::SME_STREAM_VISUAL_IMPAIRED),
            (d.comment, crate::SME_STREAM_COMMENT),
            (d.original, crate::SME_STREAM_ORIGINAL),
            (d.dub, crate::SME_STREAM_DUB),
            (d.attached_pic, crate::SME_STREAM_ATTACHED_PIC),
        ] {
            if set {
                flags |= bit;
            }
        }
        Some(SmeStreamInfo {
            index,
            kind: kind_code(stream.kind),
            flags,
            width: stream.width.unwrap_or(0),
            height: stream.height.unwrap_or(0),
            sample_rate: stream.sample_rate.unwrap_or(0),
            channels: stream.channels.unwrap_or(0),
            reserved: 0,
            time_base_num: stream.time_base.num,
            time_base_den: stream.time_base.den,
            duration_ticks,
            duration_time_base_num,
            duration_time_base_den,
            duration_ms,
        })
    }

    /// The bytes of one variable-length field (`SME_STREAM_FIELD_*`): empty when the stream does not have it.
    /// `Err(true)` for an index out of range, `Err(false)` for an unknown field.
    pub(crate) fn stream_bytes(&self, index: u32, field: u32) -> Result<&[u8], bool> {
        let stream = self.stream(index).ok_or(true)?;
        fn text(value: Option<&str>) -> &[u8] {
            value.unwrap_or_default().as_bytes()
        }
        Ok(match field {
            SME_STREAM_FIELD_CODEC_NAME => stream.codec_name().as_bytes(),
            SME_STREAM_FIELD_LANGUAGE => text(stream.language.as_deref()),
            SME_STREAM_FIELD_PROFILE => text(stream.profile.as_deref()),
            SME_STREAM_FIELD_PIX_FMT => text(stream.pix_fmt.as_deref()),
            SME_STREAM_FIELD_CHANNEL_LAYOUT => text(stream.channel_layout),
            SME_STREAM_FIELD_CODEC_PRIVATE => &stream.codec_private,
            _ => return Err(false),
        })
    }
}
