// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Vitor Sessak
// Copyright (c) Stratos Contributors. Modified: ported the VQF probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/vqf.c @ 1041abdc962f

//! Probe implementation for TwinVQ (VQF).
//!
//! Maps FFmpeg's `vqf_read_header` into `sme probe` through the header port in [`crate::vqf_header`]: one or two channels,
//! the header's bit rate and sample rate, and the stream time base `block_size / sample_rate`. The duration is the
//! reader's bit-rate estimate from the bytes after the header (the demuxer sets none). The
//! packets start at the `DATA` tag, so the first packet has no timestamp and ffprobe prints start time 0.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;
use crate::vqf_header;

/// The largest header read: the `TWIN` header with its tags. A header that does not fit goes to ffprobe.
const MAX_HEADER_BYTES: u64 = 64 * 1024;
/// The size of the `COMM` bytes kept as the codec extradata (`extradata_size`).
const EXTRADATA_BYTES: u64 = 12;

/// The duration in time-base ticks, from the bytes after the header and the bit rate: `av_rescale(bytes * 8, den,
/// bit_rate * num)`, rounded to nearest. ffprobe takes this estimate, not the packets the reader returns (the packet
/// sizes follow a bit accumulator, so the count does not give the same answer).
fn estimated_ticks(bytes: u64, bit_rate: u64, time_base: (u32, u32)) -> Option<u64> {
    let (num, den) = time_base;
    let denominator = u128::from(bit_rate).checked_mul(u128::from(num))?;
    if denominator == 0 {
        return None;
    }
    let numerator = u128::from(bytes).checked_mul(8)?.checked_mul(u128::from(den))?;
    u64::try_from((numerator + denominator / 2) / denominator).ok()
}

/// Probe a TwinVQ file using its header and the packets the reader returns.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let mut prefix = vec![0u8; usize::try_from(len.min(MAX_HEADER_BYTES)).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    let header =
        vqf_header::parse(&prefix).map_err(|_| Error::Unsupported("a TwinVQ header this reader does not model"))?;
    if !header.decoder_supported() {
        return Err(Error::Unsupported("a TwinVQ stream with more than two channels"));
    }
    if header.data_offset + 4 > prefix.len() as u64 && len > prefix.len() as u64 {
        return Err(Error::Unsupported(
            "a TwinVQ header that runs past the prefix this probe reads",
        ));
    }
    let data_bytes = len
        .checked_sub(header.data_offset)
        .ok_or(Error::Unsupported("a TwinVQ file without frames after its header"))?;
    let count = estimated_ticks(data_bytes, header.bit_rate, header.time_base)
        .filter(|&count| count > 0)
        .ok_or(Error::Unsupported("a TwinVQ file with no duration"))?;

    let (num, den) = header.time_base;
    let time_base = Rational {
        num: u64::from(num),
        den: u64::from(den),
    };
    let duration = TimeValue {
        ticks: count,
        time_base,
    };
    let duration_us = duration
        .in_units(1_000_000)
        .ok_or(Error::Unsupported("TwinVQ duration does not fit in microseconds"))?;
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::TwinVq,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(header.sample_rate),
        channels: Some(header.channels),
        channel_layout: Some(if header.channels == 1 { "mono" } else { "stereo" }),
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(duration),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(header.bit_rate),
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: "VQF TwinVQ",
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("fltp"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(count),
            extradata_size: EXTRADATA_BYTES as usize,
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
        container: Container::Vqf,
        duration: Some(TimeValue::new(duration_us, 1_000_000)),
        bit_rate: Some(format_bit_rate).filter(|&rate| rate > 0),
        probe_score: Some(u32::from(vqf_header::probe_score(&prefix))),
        start_time: Some(TimeValue::new(0, 1_000_000)),
        tags: header.tags.entries.clone(),
        tags_complete: header.tags.complete,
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

    const MONO_22050_32K: &[u8] = include_bytes!("../tests/fixtures/vqf_probe/mono_22050_32k.vqf");
    const TAGS_TITLE_AUTHOR: &[u8] = include_bytes!("../tests/fixtures/vqf_probe/tags_title_author.vqf");

    #[test]
    fn the_estimate_rounds_to_the_nearest_tick() {
        // 3724 bytes after the header at 32000 bit/s in 512/22050 s: 40.09 ticks, printed 40 (0.928798 s)
        assert_eq!(estimated_ticks(3724, 32_000, (256, 11_025)), Some(40));
        // 364 bytes at 8000 bit/s in 512/11025 s: 7.84 ticks, printed 8 (0.371519 s)
        assert_eq!(estimated_ticks(364, 8_000, (512, 11_025)), Some(8));
        assert_eq!(estimated_ticks(364, 0, (512, 11_025)), None);
    }

    #[test]
    fn mono_22050_matches_the_reference() {
        // ffprobe: duration_ts=40 duration=0.928798 format bit_rate=32420, time_base 256/11025, start_time 0
        let result = probe(&mut SliceSource::new(MONO_22050_32K)).expect("probe");
        assert_eq!(result.format.container, Container::Vqf);
        assert_eq!(result.format.format_name(), "vqf");
        assert_eq!(result.format.bit_rate, Some(32_420));
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("0.928798".to_string())
        );
        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::TwinVq);
        assert_eq!(stream.channel_layout, Some("mono"));
        assert_eq!(stream.time_base.to_string(), "256/11025");
        assert_eq!(stream.bit_rate, Some(32_000));
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.duration_ts), Some(40));
        assert_eq!(stream.ffprobe_extra.as_ref().map(|e| e.extradata_size), Some(12));
    }

    #[test]
    fn tags_follow_the_conversion_table() {
        let result = probe(&mut SliceSource::new(TAGS_TITLE_AUTHOR)).expect("probe");
        assert_eq!(
            result.format.tags,
            vec![
                ("title".to_string(), "Song".to_string()),
                ("author".to_string(), "Someone".to_string())
            ]
        );
        assert!(result.format.tags_complete);
    }

    #[test]
    fn a_cut_header_is_left_to_ffprobe() {
        assert!(matches!(
            probe(&mut SliceSource::new(&MONO_22050_32K[..40])),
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
