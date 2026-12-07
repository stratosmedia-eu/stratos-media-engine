// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2013 James Almer
// Copyright (c) Stratos Contributors. Modified: ported the RSD probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/rsd.c @ 1041abdc962f

//! The RSD probe: what `rsd_probe` and `rsd_read_header` make of an `.rsd` file.
//!
//! **Served:** an RSD file ([`rsd_header::parse`]) with a supported audio codec:
//! - `pcm_s16le` (tag `PCM `) and `pcm_s16be` (tag `PCMB`), `s16` format, 16 bits per sample, bit rate `rate * channels * 16`.
//! - `adpcm_thp` (tag `WADP`), `s16p` format, 0 bits per sample, extradata `32 * channels`.
//! - `adpcm_thp_le` (tag `GADP`), `s16p` format, 0 bits per sample, 32 bytes extradata.
//! - `adpcm_psx` (tag `VAG `), `s16p` format, 0 bits per sample.
//! - `adpcm_ima_rad` (tag `RADP`), `s16` format, 0 bits per sample.
//! - `adpcm_ima_wav` (tag `XADP`), `s16p` format, 4 bits per sample, bit rate `rate * channels * 4`.
//!
//! Durations are computed from data bytes (`filesize - data_offset`):
//! - PCM: `data_bytes / 2 / channels`.
//! - THP: `(data_bytes / (8 * channels)) * 14`.
//! - THP_LE: `(data_bytes * 14) / (8 * channels)`.
//! - PSX: `(data_bytes / (16 * channels)) * 28`.
//! - IMA RAD: `(data_bytes / (20 * channels)) * 32`.
//! - IMA WAV: `(data_bytes / (36 * channels)) * 65`.
//!
//! **Falls back** ([`Error::Unsupported`] with the reason): `xma2` (decoder fails in reference ffprobe), `ogg` (not
//! implemented in FFmpeg), files shorter than the data offset, data sizes exceeding `INT_MAX`, and headers refused by
//! the port.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::rsd_header::{self, RsdHeader};
use crate::source::ByteSource;

/// Maximum bytes of header to read from the source for probing.
const MAX_HEADER_READ: usize = 64 * 1024;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes an RSD file.
///
/// # Errors
///
/// [`Error::Unsupported`] for shapes outside the served envelope; [`Error::Malformed`] for a header
/// [`rsd_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < 20 {
        return unsupported("file too short for an RSD header");
    }
    let read_len = usize::try_from(len).map_or(MAX_HEADER_READ, |l| l.min(MAX_HEADER_READ));
    let mut head = vec![0u8; read_len];
    source.read_exact_at(0, &mut head)?;

    let score = rsd_header::probe_score(&head);
    if score == 0 {
        return unsupported("an RSD header the reader's probe refuses");
    }
    let header: RsdHeader = rsd_header::parse(&head)?;
    if i32::try_from(header.sample_rate).is_err() {
        return unsupported("an RSD sample rate above the reader's int");
    }

    if len < header.data_offset {
        return unsupported("file shorter than RSD data offset");
    }
    let data_bytes = len - header.data_offset;
    if data_bytes > u64::from(i32::MAX as u32) {
        return unsupported("RSD data size exceeds INT_MAX");
    }

    let ch = u64::from(header.channels);
    if ch == 0 {
        return unsupported("RSD channels is zero");
    }

    let (codec, sample_fmt, bits_per_sample, codec_tag, extradata_size, ticks, bit_rate) = match header.codec_name {
        "pcm_s16le" => {
            let frame = ch.checked_mul(2).ok_or(Error::Unsupported("channel overflow"))?;
            let ticks = data_bytes.checked_div(frame).unwrap_or(0);
            let br = u64::from(header.sample_rate)
                .checked_mul(ch)
                .and_then(|x| x.checked_mul(16));
            (CodecId::PcmS16le, "s16", 16u32, 0x204d_4350u32, 0usize, ticks, br)
        }
        "pcm_s16be" => {
            let frame = ch.checked_mul(2).ok_or(Error::Unsupported("channel overflow"))?;
            let ticks = data_bytes.checked_div(frame).unwrap_or(0);
            let br = u64::from(header.sample_rate)
                .checked_mul(ch)
                .and_then(|x| x.checked_mul(16));
            (CodecId::PcmS16be, "s16", 16u32, 0x424d_4350u32, 0usize, ticks, br)
        }
        "adpcm_thp" => {
            let block = ch.checked_mul(8).ok_or(Error::Unsupported("channel overflow"))?;
            let ticks = data_bytes
                .checked_div(block)
                .and_then(|b| b.checked_mul(14))
                .unwrap_or(0);
            (
                CodecId::AdpcmThp,
                "s16p",
                0u32,
                0x5044_4157u32,
                header.extra_data.len(),
                ticks,
                None,
            )
        }
        "adpcm_thp_le" => {
            let block = ch.checked_mul(8).ok_or(Error::Unsupported("channel overflow"))?;
            let ticks = data_bytes
                .checked_mul(14)
                .and_then(|m| m.checked_div(block))
                .unwrap_or(0);
            (
                CodecId::AdpcmThpLe,
                "s16p",
                0u32,
                0x5044_4147u32,
                header.extra_data.len(),
                ticks,
                None,
            )
        }
        "adpcm_psx" => {
            let block = ch.checked_mul(16).ok_or(Error::Unsupported("channel overflow"))?;
            let ticks = data_bytes
                .checked_div(block)
                .and_then(|b| b.checked_mul(28))
                .unwrap_or(0);
            (CodecId::AdpcmPsx, "s16p", 0u32, 0x2047_4156u32, 0usize, ticks, None)
        }
        "adpcm_ima_rad" => {
            let block = ch.checked_mul(20).ok_or(Error::Unsupported("channel overflow"))?;
            let ticks = data_bytes
                .checked_div(block)
                .and_then(|b| b.checked_mul(32))
                .unwrap_or(0);
            (CodecId::AdpcmImaRad, "s16", 0u32, 0x5044_4152u32, 0usize, ticks, None)
        }
        "adpcm_ima_wav" => {
            let block = ch.checked_mul(36).ok_or(Error::Unsupported("channel overflow"))?;
            let ticks = data_bytes
                .checked_div(block)
                .and_then(|b| b.checked_mul(65))
                .unwrap_or(0);
            let br = u64::from(header.sample_rate)
                .checked_mul(ch)
                .and_then(|x| x.checked_mul(4));
            (CodecId::AdpcmImaWav, "s16p", 4u32, 0x5044_4158u32, 0usize, ticks, br)
        }
        _ => return unsupported("unsupported RSD codec"),
    };
    // `av_get_audio_frame_duration2` returns a C `int`: the ADPCM frame rule yields 0 when the sample count does not
    // fit (the PSX `INT_MAX / 28` check, `tmp != (int)tmp`, the THP_LE product wrapping negative under `FFMAX(0, ..)`).
    let ticks = match header.codec_name {
        "adpcm_psx" | "adpcm_ima_rad" | "adpcm_ima_wav" | "adpcm_thp_le" if i32::try_from(ticks).is_err() => 0,
        _ => ticks,
    };

    let time_base = Rational {
        num: 1,
        den: u64::from(header.sample_rate),
    };
    let stream_duration = Some(TimeValue { ticks, time_base });

    let (format_duration, format_bit_rate) = match TimeValue::new(ticks, header.sample_rate).in_units(1_000_000) {
        Some(us) if us > 0 => {
            let br = (len as f64 * 8.0 * 1_000_000.0 / us as f64) as u64;
            (Some(TimeValue::new(us, 1_000_000)), Some(br))
        }
        _ => (None, None),
    };

    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or_default();

    let format = FormatInfo {
        container: Container::Rsd,
        duration: format_duration,
        bit_rate: format_bit_rate,
        probe_score: Some(u32::from(score)),
        start_time: None,
        tags: Vec::new(),
        tags_complete: true,
        attachments_complete: true,
    };

    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(header.sample_rate),
        channels: Some(header.channels),
        channel_layout: None,
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: stream_duration,
        language: None,
        disposition: Disposition::default(),
        bit_rate,
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        color_range: None,
        color_space: None,
        color_transfer: None,
        color_primaries: None,
        video_signal_known: true,
        codec_private: Vec::new(),
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
            extradata_size,
            audio_service_type: None,
        }),
        sample_aspect_ratio: None,
        display_aspect_ratio: None,
        field_order: None,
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

    fn make_test_rsd(
        version: u8,
        tag: &[u8; 4],
        channels: u32,
        rate: u32,
        start_word: Option<u32>,
        extra_head: &[u8],
        data_len: usize,
    ) -> Vec<u8> {
        let mut out = b"RSD".to_vec();
        out.push(b'0' + version);
        out.extend_from_slice(tag);
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if let Some(word) = start_word {
            out.extend_from_slice(&word.to_le_bytes());
        }
        if !extra_head.is_empty() {
            out.extend_from_slice(extra_head);
        }
        let target_start = start_word.unwrap_or(0x800) as usize;
        if out.len() < target_start {
            out.resize(target_start, 0);
        }
        out.extend(vec![0xAA; data_len]);
        out
    }

    #[test]
    fn probes_pcm_s16le_rsd() {
        let bytes = make_test_rsd(4, b"PCM ", 2, 44100, None, &[], 2048);
        let mut src = SliceSource::new(&bytes);
        let res = probe(&mut src).expect("probed");
        assert_eq!(res.format.container, Container::Rsd);
        assert_eq!(res.streams.len(), 1);
        let s = &res.streams[0];
        assert_eq!(s.codec, CodecId::PcmS16le);
        assert_eq!(s.channels, Some(2));
        assert_eq!(s.sample_rate, Some(44100));
        assert_eq!(s.channel_layout, None);
        assert_eq!(s.bit_rate, Some(44100 * 2 * 16));
        let extra = s.ffprobe_extra.as_ref().unwrap();
        assert_eq!(extra.duration_ts, Some(512));
        assert_eq!(extra.bits_per_sample, 16);
        assert_eq!(extra.sample_fmt, Some("s16"));
    }

    #[test]
    fn probes_adpcm_thp_rsd() {
        let mut extra = vec![0u8; 0x800 - 24];
        // At 0x1A4 - 24: table for 2 channels
        let table_start = (0x1A4 - 24) as usize;
        extra[table_start..table_start + 32].fill(1);
        extra[table_start + 40..table_start + 72].fill(2);
        let bytes = make_test_rsd(3, b"WADP", 2, 32000, Some(0x800), &extra, 2048);
        let mut src = SliceSource::new(&bytes);
        let res = probe(&mut src).expect("probed");
        let s = &res.streams[0];
        assert_eq!(s.codec, CodecId::AdpcmThp);
        let extra = s.ffprobe_extra.as_ref().unwrap();
        assert_eq!(extra.duration_ts, Some((2048 / 16) * 14));
        assert_eq!(extra.extradata_size, 64);
        assert_eq!(extra.sample_fmt, Some("s16p"));
    }

    #[test]
    fn probes_adpcm_thp_le_rsd() {
        let extra = vec![1u8; 32];
        let bytes = make_test_rsd(3, b"GADP", 1, 32000, Some(64), &extra, 1024);
        let mut src = SliceSource::new(&bytes);
        let res = probe(&mut src).expect("probed");
        let s = &res.streams[0];
        assert_eq!(s.codec, CodecId::AdpcmThpLe);
        let extra = s.ffprobe_extra.as_ref().unwrap();
        assert_eq!(extra.duration_ts, Some((1024 * 14) / 8));
        assert_eq!(extra.extradata_size, 32);
        assert_eq!(extra.sample_fmt, Some("s16p"));
    }

    #[test]
    fn probes_adpcm_psx_rsd() {
        let bytes = make_test_rsd(3, b"VAG ", 2, 44100, None, &[], 2048);
        let mut src = SliceSource::new(&bytes);
        let res = probe(&mut src).expect("probed");
        let s = &res.streams[0];
        assert_eq!(s.codec, CodecId::AdpcmPsx);
        let extra = s.ffprobe_extra.as_ref().unwrap();
        assert_eq!(extra.duration_ts, Some((2048 / 32) * 28));
        assert_eq!(extra.sample_fmt, Some("s16p"));
    }

    #[test]
    fn zero_data_bytes_gives_zero_duration_ts_and_none_format_duration() {
        let bytes = make_test_rsd(4, b"PCM ", 2, 44100, None, &[], 0);
        let mut src = SliceSource::new(&bytes);
        let res = probe(&mut src).expect("probed");
        assert_eq!(res.format.duration, None);
        assert_eq!(res.format.bit_rate, None);
        let s = &res.streams[0];
        let extra = s.ffprobe_extra.as_ref().unwrap();
        assert_eq!(extra.duration_ts, Some(0));
    }

    #[test]
    fn unsupported_codec_xma2_falls_back() {
        let mut bytes = make_test_rsd(6, b"XMA ", 2, 48000, None, &[], 2048);
        bytes[0x800..0x80c].fill(0);
        let mut src = SliceSource::new(&bytes);
        assert!(matches!(probe(&mut src), Err(Error::Unsupported(_))));
    }

    #[test]
    fn shorter_than_data_offset_falls_back() {
        let bytes = b"RSD4PCM \x02\0\0\0\x10\0\0\0\x44\xac\0\0\0\0\0\0".to_vec();
        let mut src = SliceSource::new(&bytes);
        assert!(matches!(probe(&mut src), Err(Error::Unsupported(_))));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
