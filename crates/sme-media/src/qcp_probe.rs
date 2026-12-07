// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Kenan Gillet
// Copyright (c) Stratos Contributors. Modified: ported the QCP probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/qcp.c @ 1041abdc962f

//! Probe implementation for QCP.
//!
//! Maps FFmpeg's `qcp_read_header` into `sme probe` through the header port in [`crate::qcp_header`]: QCELP (13k), EVRC,
//! SMV and 4GV, mono, with the sample rate and bit rate of the header. The demuxer sets no duration, so ffprobe estimates
//! it from the file size less the 170-byte header and the bit rate, in 1/90000 s. The packets have no timestamps, so ffprobe
//! prints no start time, and the codec sample format is `flt` for QCELP and EVRC only.
//! Falls back to ffprobe for a zero sample rate and for a header the port refuses.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::qcp_header::{self, HEADER_LEN};
use crate::source::ByteSource;

/// The time base the reference gives the estimated stream duration (`1/90000`).
const TIME_BASE_DEN: u32 = 90_000;

/// Probe a QCP file using its header and the size estimate of the duration.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < HEADER_LEN as u64 {
        return Err(Error::Unsupported("a QCP file shorter than its header"));
    }
    let mut head = [0u8; HEADER_LEN];
    source.read_exact_at(0, &mut head)?;
    let header = qcp_header::parse(&head).map_err(|_| Error::Unsupported("an unsupported or malformed QCP header"))?;
    if header.sample_rate == 0 {
        return Err(Error::Unsupported("a QCP sample rate of zero"));
    }

    let (codec, codec_long_name, sample_fmt) = match header.codec_name {
        "qcelp" => (CodecId::Qcelp, "QCELP / PureVoice", Some("flt")),
        "evrc" => (CodecId::Evrc, "EVRC (Enhanced Variable Rate Codec)", Some("flt")),
        "smv" => (CodecId::Smv, "SMV (Selectable Mode Vocoder)", None),
        _ => (CodecId::FourGv, "4GV (Fourth Generation Vocoder)", None),
    };

    // FFmpeg estimate_timings_from_bit_rate: the bytes after the header, times eight, over the bit rate, in ticks of
    // the 1/90000 stream time base (av_rescale rounds to nearest). A zero bit rate, or no bytes after the header, gives
    // no duration.
    let bit_rate = u64::from(header.bit_rate);
    let data_bytes = len - HEADER_LEN as u64;
    let ticks = if bit_rate == 0 || data_bytes == 0 {
        None
    } else {
        let num = u128::from(data_bytes) * 8 * u128::from(TIME_BASE_DEN);
        let ticks = (num + u128::from(bit_rate) / 2) / u128::from(bit_rate);
        Some(u64::try_from(ticks).map_err(|_| Error::Unsupported("QCP duration overflow"))?)
    };
    let time_base = Rational {
        num: 1,
        den: u64::from(TIME_BASE_DEN),
    };
    let duration_us = match ticks {
        Some(ticks) => TimeValue::new(ticks, TIME_BASE_DEN)
            .in_units(1_000_000)
            .ok_or(Error::Unsupported("QCP duration does not fit in microseconds"))?,
        None => 0,
    };
    let format_duration = (duration_us > 0).then(|| TimeValue::new(duration_us, 1_000_000));
    // ffprobe's format bit rate: the file size over the format duration; without a duration, the stream's bit rate.
    let format_bit_rate = if duration_us > 0 {
        Some((len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64).filter(|&rate| rate > 0)
    } else {
        (bit_rate != 0).then_some(bit_rate)
    };

    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(u32::from(header.sample_rate)),
        channels: Some(1),
        channel_layout: Some("mono"),
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: ticks.map(|ticks| TimeValue { ticks, time_base }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: (bit_rate != 0).then_some(bit_rate),
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt,
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: ticks,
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

    let format = FormatInfo {
        container: Container::Qcp,
        duration: format_duration,
        bit_rate: format_bit_rate,
        probe_score: Some(100),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    /// A header with the QCELP GUID, 8800 bit/s, 8000 Hz; `data` bytes after the header.
    fn file(data: usize) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0QLCMfmt ".to_vec();
        out.resize(22, 0); // chunk size and version
        out.push(0x41);
        out.extend_from_slice(&[
            0x6D, 0x7F, 0x5E, 0x15, 0xB1, 0xD0, 0x11, 0xBA, 0x91, 0x00, 0x80, 0x5F, 0xB4, 0xB9, 0x7E,
        ]);
        out.resize(120, 0);
        out.extend_from_slice(&8800u16.to_le_bytes());
        out.extend_from_slice(&35u16.to_le_bytes());
        out.extend_from_slice(&[0; 2]);
        out.extend_from_slice(&8000u16.to_le_bytes());
        out.resize(HEADER_LEN, 0);
        out.resize(HEADER_LEN + data, 0x55);
        out
    }

    #[test]
    fn qcelp_estimate_matches_the_reference() {
        // ffprobe on 878 bytes: duration_ts=57927 (1/90000) duration=0.643633, format bit_rate=10913
        let bytes = file(708);
        let result = probe(&mut SliceSource::new(&bytes)).expect("probe");
        assert_eq!(result.format.container, Container::Qcp);
        assert_eq!(result.format.format_name(), "qcp");
        assert_eq!(result.format.bit_rate, Some(10_913));
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("0.643633".to_string())
        );
        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::Qcelp);
        assert_eq!(stream.bit_rate, Some(8800));
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.duration_ts), Some(57_927));
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.sample_fmt), Some("flt"));
    }

    #[test]
    fn a_header_without_data_has_no_duration_and_the_stream_bit_rate() {
        // ffprobe: duration N/A, format bit_rate 8800
        let result = probe(&mut SliceSource::new(&file(0))).expect("probe");
        assert_eq!(result.format.duration, None);
        assert_eq!(result.format.bit_rate, Some(8800));
        assert_eq!(result.streams[0].duration, None);
    }

    #[test]
    fn a_zero_bit_rate_has_no_duration() {
        let mut bytes = file(100);
        bytes[120..122].copy_from_slice(&[0, 0]);
        let result = probe(&mut SliceSource::new(&bytes)).expect("probe");
        assert_eq!(result.format.duration, None);
        assert_eq!(result.format.bit_rate, None);
        assert_eq!(result.streams[0].bit_rate, None);
    }

    #[test]
    fn a_zero_sample_rate_and_a_cut_header_are_left_to_ffprobe() {
        let mut bytes = file(100);
        bytes[126..128].copy_from_slice(&[0, 0]);
        assert!(matches!(
            probe(&mut SliceSource::new(&bytes)),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            probe(&mut SliceSource::new(&file(0)[..100])),
            Err(Error::Unsupported(_))
        ));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe(&mut SliceSource::new(&bytes));
        }
    }
}
