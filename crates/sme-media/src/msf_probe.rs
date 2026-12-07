// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Sony PS3 MSF probe to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/msf.c @ 1041abdc962f

//! The Sony PS3 MSF probe: what `msf_probe` and `msf_read_header` (`libavformat/msf.c`) make of an `.msf` file.
//!
//! **Served:** an MSF file ([`msf_header::parse`]) with PCM (`pcm_s16be`, `pcm_s16le`), ADPCM (`adpcm_psx`),
//! ATRAC3 (codecs 4, 5, 6), or MP3 (codec 7) with a valid first MP3 frame.
//! **Falls back:** short header (< 20 bytes), unknown codecs, ATRAC3 joint stereo (codec 4) with fewer than 2 channels,
//! MP3 without a valid frame or with frame parameters mismatching the MSF header.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::msf_header::{self, MsfCodec};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, RetainedBytes, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codec of an MSF header: codec id, `sample_fmt`, bits per sample.
fn codec_of(codec: MsfCodec) -> (CodecId, &'static str, u32) {
    match codec {
        MsfCodec::PcmS16Be => (CodecId::PcmS16be, "s16", 16),
        MsfCodec::PcmS16Le => (CodecId::PcmS16le, "s16", 16),
        MsfCodec::AdpcmPsx => (CodecId::AdpcmPsx, "s16p", 0),
        MsfCodec::Atrac3 => (CodecId::Atrac3, "fltp", 0),
        MsfCodec::Mp3 => (CodecId::Mp3, "fltp", 0),
    }
}

/// Searches `bytes` for the first valid MPEG audio Layer III audio frame, skipping ID3v2 and Xing/Info tag frames.
fn find_mp3_header(bytes: &[u8]) -> Option<crate::mpeg_audio_header::MpegAudioHeader> {
    let mut offset = 0;
    if bytes.starts_with(b"ID3") && bytes.len() >= 10 {
        if let Some(tag_hdr) = bytes.get(..10) {
            let b6 = tag_hdr.get(6).copied().unwrap_or(0);
            let b7 = tag_hdr.get(7).copied().unwrap_or(0);
            let b8 = tag_hdr.get(8).copied().unwrap_or(0);
            let b9 = tag_hdr.get(9).copied().unwrap_or(0);
            let size = (usize::from(b6 & 0x7f) << 21)
                | (usize::from(b7 & 0x7f) << 14)
                | (usize::from(b8 & 0x7f) << 7)
                | usize::from(b9 & 0x7f);
            let footer = if tag_hdr.get(5).is_some_and(|f| f & 0x10 != 0) {
                10
            } else {
                0
            };
            offset = 10 + size + footer;
        }
    }
    let end = bytes.len().saturating_sub(4);
    while offset < end {
        if bytes.get(offset) == Some(&0xFF) {
            if let Some(slice) = bytes.get(offset..) {
                if let Ok(hdr) = crate::mpeg_audio_header::parse(slice) {
                    if hdr.layer == 3 {
                        let lsf = usize::from(hdr.version_id != 3);
                        let mono = usize::from(hdr.channels == 1);
                        let xing_offset = match (lsf, mono) {
                            (0, 0) => 36,
                            (0, 1) | (1, 0) => 21,
                            _ => 13,
                        };
                        let is_xing = bytes
                            .get(offset + xing_offset..offset + xing_offset + 4)
                            .is_some_and(|tag| tag == b"Xing" || tag == b"Info");
                        if !is_xing {
                            return Some(hdr);
                        }
                        if let Some(sz) = hdr.frame_size {
                            offset = offset.saturating_add(usize::try_from(sz).unwrap_or(1));
                            continue;
                        }
                    }
                }
            }
        }
        offset += 1;
    }
    None
}

/// Probes a Sony PS3 MSF file.
///
/// # Errors
///
/// [`Error::Unsupported`] for unsupported codecs or unparseable MP3 streams; [`Error::Malformed`] for a header
/// [`msf_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let head_len = usize::try_from(len).map_or(msf_header::DATA_OFFSET, |l| l.min(msf_header::DATA_OFFSET));
    let mut head = vec![0u8; head_len];
    source.read_exact_at(0, &mut head)?;

    let score = msf_header::probe_score(&head);
    if score == 0 {
        return unsupported("an MSF header the reader's probe refuses");
    }

    let header = msf_header::parse(&head)?;
    let (codec, sample_fmt, bits) = codec_of(header.codec);

    let raw_codec = head
        .get(4..8)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_be_bytes);
    if raw_codec == 4 && header.channels < 2 {
        return unsupported("ATRAC3 joint stereo requires at least 2 channels");
    }

    let channels = u64::from(header.channels);
    let rate = header.sample_rate;

    let (bit_rate, channel_layout, mime_codec_string, codec_private) = match header.codec {
        MsfCodec::PcmS16Be | MsfCodec::PcmS16Le => {
            let br = u64::from(rate)
                .checked_mul(channels)
                .and_then(|v| v.checked_mul(16))
                .ok_or(Error::Unsupported("MSF bit rate overflow"))?;
            (Some(br), None, String::new(), Vec::new())
        }
        MsfCodec::AdpcmPsx => (None, None, String::new(), Vec::new()),
        MsfCodec::Atrac3 => {
            let priv_data = header.extradata.map(|e| e.to_vec()).unwrap_or_default();
            (None, None, String::new(), priv_data)
        }
        MsfCodec::Mp3 => {
            let read_len = usize::try_from(len.saturating_sub(64)).unwrap_or(0).min(65536);
            if read_len < 4 {
                return unsupported("no MP3 audio payload");
            }
            let mut mp3_bytes = vec![0u8; read_len];
            source.read_exact_at(64, &mut mp3_bytes)?;
            let Some(hdr) = find_mp3_header(&mp3_bytes) else {
                return unsupported("no valid MP3 frame found");
            };
            if hdr.sample_rate != rate || u32::from(hdr.channels) != header.channels {
                return unsupported("MP3 frame header does not match MSF header");
            }
            let Some(mp3_br) = hdr.bit_rate else {
                return unsupported("MP3 frame has no bit rate");
            };
            let layout = match header.channels {
                1 => Some("mono"),
                2 => Some("stereo"),
                _ => None,
            };
            (Some(u64::from(mp3_br)), layout, "mp4a.40.34".to_owned(), Vec::new())
        }
    };

    let mut retained = RetainedBytes::default();
    retained.add(codec_private.len(), 0).map_err(Error::Malformed)?;
    let extradata_size = codec_private.len();

    // `msf_read_header` reads the size into a C `int`: above `i32::MAX` it is negative, the reference's frame duration is
    // then 0 and ffprobe prints a stream duration of 0 and no format duration; that shape is left to ffprobe
    // (declared sizes 0xFFFFFFF0 and 0xFFFFFFFF).
    if i32::try_from(header.size).is_err() {
        return Err(Error::Unsupported("an MSF size above the reader's int"));
    }
    let raw_size = u64::from(header.size);
    let duration_ts = match header.codec {
        MsfCodec::PcmS16Be | MsfCodec::PcmS16Le => raw_size / (2 * channels),
        MsfCodec::AdpcmPsx => (raw_size / (16 * channels))
            .checked_mul(28)
            .ok_or(Error::Unsupported("MSF duration overflow"))?,
        MsfCodec::Atrac3 => {
            let ba = u64::from(header.block_align);
            let framecount = raw_size.checked_div(ba).filter(|&fc| fc > 0).unwrap_or(1);
            framecount
                .checked_mul(1024)
                .ok_or(Error::Unsupported("MSF duration overflow"))?
        }
        MsfCodec::Mp3 => {
            if rate <= 24_000 {
                576
            } else {
                1152
            }
        }
    };

    let time_base = Rational {
        num: 1,
        den: u64::from(rate),
    };
    let stream_duration = TimeValue {
        ticks: duration_ts,
        time_base,
    };
    let duration_us = if duration_ts > 0 {
        stream_duration.in_units(1_000_000)
    } else {
        None
    };
    let (format_duration, format_bit_rate) = match duration_us {
        Some(us) if us > 0 => {
            let dur = TimeValue::new(us, 1_000_000);
            let br = (len as f64 * 8.0 * 1_000_000.0 / us as f64) as u64;
            (Some(dur), (br > 0).then_some(br))
        }
        _ => (None, None),
    };

    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or_default();
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(rate),
        channels: Some(header.channels),
        channel_layout,
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(stream_duration),
        language: None,
        disposition: Disposition::default(),
        bit_rate,
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: long_name,
            mime_codec_string,
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample: bits,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(duration_ts),
            extradata_size,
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
        codec_private,
    };

    let format = FormatInfo {
        container: Container::Msf,
        duration: format_duration,
        bit_rate: format_bit_rate,
        probe_score: Some(u32::from(score)),
        start_time: None,
        tags: Vec::new(),
        tags_complete: true,
        attachments_complete: true,
    };

    Ok(ProbeResult {
        format,
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: None,
    })
}
