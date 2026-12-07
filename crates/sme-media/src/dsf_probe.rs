// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2014 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported the DSF probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/dsfdec.c @ 1041abdc962f

//! Probe implementation for DSD Stream File (DSF).
//!
//! Maps FFmpeg's `dsf_read_header` and `estimate_timings_from_bit_rate` into `sme probe`.
//! Supports `dsd_lsbf_planar` and `dsd_msbf_planar` across the 7 standard DSF channel layouts:
//! mono (1), stereo (2), 3.0 (3), quad (4), 4.0 (5), 5.0 (6), 5.1 (7).
//! Falls back to ffprobe on ID3 metadata other than a lone empty tag, empty audio data, a first packet that is also the
//! last, or malformed headers.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

const HEADER_LEN: usize = 92;

fn channel_layout(channel_type: u32) -> Option<&'static str> {
    match channel_type {
        1 => Some("mono"),
        2 => Some("stereo"),
        3 => Some("3.0"),
        4 => Some("quad"),
        5 => Some("4.0"),
        6 => Some("5.0"),
        7 => Some("5.1"),
        _ => None,
    }
}

/// Probe a DSF file using its headers and stream facts.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len <= HEADER_LEN as u64 {
        return Err(Error::Unsupported("DSF without audio data"));
    }

    let mut head = [0u8; HEADER_LEN];
    source.read_exact_at(0, &mut head)?;
    let header =
        crate::dsf_header::parse(&head).map_err(|_| Error::Unsupported("unsupported or malformed DSF header"))?;

    if header.sample_rate == 0 {
        return Err(Error::Unsupported("invalid DSF sample rate"));
    }

    let channel_layout =
        channel_layout(header.channel_type).ok_or(Error::Unsupported("unsupported DSF channel layout"))?;

    // ffprobe prints a start time only when the reader's first `dsf_read_packet` succeeds: none for an empty data chunk
    // (`pos >= data_end`); a first packet that is also the last one (`data_size > audio_size`) takes the reader's
    // trimming path, which may fail, so it is left to ffprobe.
    let header_end = HEADER_LEN as u64;
    if header.data_end <= header_end {
        return Err(Error::Unsupported("an empty DSF data chunk"));
    }
    if header.data_size > header.audio_size
        && header.data_end.checked_sub(u64::from(header.block_align)) == Some(header_end)
    {
        return Err(Error::Unsupported("a DSF whose first packet is its last"));
    }

    // If ID3 metadata exists at metadata_offset, check if it contains actual tags/frames.
    if header.metadata_offset != 0 && header.metadata_offset < len {
        let mut id3_hdr = [0u8; 10];
        if source.read_exact_at(header.metadata_offset, &mut id3_hdr).is_ok() && id3_hdr.starts_with(b"ID3") {
            // An empty tag adds nothing, but `ff_id3v2_read` goes on to the tag after it (past a footer when the flags
            // say so): only a lone empty tag without a footer is served.
            let empty = id3_hdr[5] & 0x10 == 0 && id3_hdr[6..10] == [0; 4];
            let mut next = [0u8; 3];
            let another = source
                .read_exact_at(header.metadata_offset.saturating_add(10), &mut next)
                .is_ok()
                && next == *b"ID3";
            if !empty || another {
                return Err(Error::Unsupported("DSF with ID3 metadata tags"));
            }
        }
    }

    let data_bytes = len - HEADER_LEN as u64;

    // FFmpeg demux.c estimate_timings_from_bit_rate:
    // bit_rate = channels * 8 * sample_rate
    // duration_ts = av_rescale(filesize - 92, 8LL * time_base.den, bit_rate * time_base.num)
    // av_rescale(a, b, c) = (a * b + c / 2) / c
    let bit_rate = u128::from(header.channels)
        .checked_mul(8)
        .and_then(|ch8| ch8.checked_mul(u128::from(header.sample_rate)))
        .ok_or(Error::Unsupported("bit rate overflow"))?;
    if bit_rate == 0 {
        return Err(Error::Unsupported("zero bit rate"));
    }
    let num = u128::from(data_bytes)
        .checked_mul(8)
        .and_then(|db8| db8.checked_mul(u128::from(header.sample_rate)))
        .ok_or(Error::Unsupported("duration computation overflow"))?;
    let ticks = u64::try_from(
        num.checked_add(bit_rate / 2)
            .ok_or(Error::Unsupported("duration computation overflow"))?
            / bit_rate,
    )
    .map_err(|_| Error::Unsupported("duration ticks overflow"))?;

    let time_base = Rational {
        num: 1,
        den: u64::from(header.sample_rate),
    };
    let Some(duration_us) = TimeValue::new(ticks, header.sample_rate).in_units(1_000_000) else {
        return Err(Error::Unsupported("duration does not fit in microseconds"));
    };
    if duration_us == 0 {
        return Err(Error::Unsupported("duration under a microsecond"));
    }
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let (codec, long_name) = match header.codec_name {
        "dsd_lsbf_planar" => (
            CodecId::DsdLsbfPlanar,
            "DSD (Direct Stream Digital), least significant bit first, planar",
        ),
        "dsd_msbf_planar" => (
            CodecId::DsdMsbfPlanar,
            "DSD (Direct Stream Digital), most significant bit first, planar",
        ),
        _ => return Err(Error::Unsupported("unsupported DSF codec")),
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
        channel_layout: Some(channel_layout),
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue { ticks, time_base }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(u64::try_from(bit_rate).map_err(|_| Error::Unsupported("bit rate overflow"))?),
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("fltp"),
            bits_per_sample: 8,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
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
        container: Container::Dsf,
        duration: Some(TimeValue::new(duration_us, 1_000_000)),
        bit_rate: Some(format_bit_rate),
        probe_score: Some(100),
        start_time: Some(TimeValue::new(0, 1_000_000)),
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

    const LSBF_MONO: &[u8] = include_bytes!("../tests/fixtures/dsf/lsbf_mono.dsf");
    const MSBF_STEREO: &[u8] = include_bytes!("../tests/fixtures/dsf/msbf_stereo_id3.dsf");

    #[test]
    fn probed_mono_matches_fixture() {
        let mut src = SliceSource::new(LSBF_MONO);
        let result = probe(&mut src).expect("probe mono fixture");
        assert_eq!(result.format.container, Container::Dsf);
        assert_eq!(result.format.format_name(), "dsf");
        assert_eq!(result.format.probe_score, Some(100));
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("0.011610".to_string())
        );
        assert_eq!(result.format.bit_rate, Some(2885788));
        assert_eq!(
            result.format.start_time.and_then(|t| t.ffprobe_seconds()),
            Some("0.000000".to_string())
        );

        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::DsdLsbfPlanar);
        assert_eq!(stream.channels, Some(1));
        assert_eq!(stream.channel_layout, Some("mono"));
        assert_eq!(stream.sample_rate, Some(352800));
        assert_eq!(stream.bit_rate, Some(2822400));
        assert_eq!(
            stream.duration.and_then(|d| d.ffprobe_seconds()),
            Some("0.011610".to_string())
        );
        let extra = stream.ffprobe_extra.as_ref().unwrap();
        assert_eq!(extra.duration_ts, Some(4096));
        assert_eq!(extra.bits_per_sample, 8);
        assert_eq!(extra.sample_fmt, Some("fltp"));
    }

    #[test]
    fn probed_stereo_matches_fixture() {
        let mut src = SliceSource::new(MSBF_STEREO);
        let result = probe(&mut src).expect("probe stereo fixture");
        assert_eq!(result.format.container, Container::Dsf);
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("0.011624".to_string())
        );
        assert_eq!(result.format.bit_rate, Some(5708189));

        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::DsdMsbfPlanar);
        assert_eq!(stream.channels, Some(2));
        assert_eq!(stream.channel_layout, Some("stereo"));
        assert_eq!(stream.sample_rate, Some(352800));
        assert_eq!(stream.bit_rate, Some(5644800));
        assert_eq!(
            stream.duration.and_then(|d| d.ffprobe_seconds()),
            Some("0.011624".to_string())
        );
        let extra = stream.ffprobe_extra.as_ref().unwrap();
        assert_eq!(extra.duration_ts, Some(4101));
    }

    #[test]
    fn channel_types_produce_expected_layouts() {
        assert_eq!(channel_layout(1), Some("mono"));
        assert_eq!(channel_layout(2), Some("stereo"));
        assert_eq!(channel_layout(3), Some("3.0"));
        assert_eq!(channel_layout(4), Some("quad"));
        assert_eq!(channel_layout(5), Some("4.0"));
        assert_eq!(channel_layout(6), Some("5.0"));
        assert_eq!(channel_layout(7), Some("5.1"));
        assert_eq!(channel_layout(0), None);
        assert_eq!(channel_layout(8), None);
    }

    #[test]
    fn empty_audio_data_falls_back() {
        let empty = LSBF_MONO[..92].to_vec();
        let mut src = SliceSource::new(&empty);
        assert!(matches!(probe(&mut src), Err(Error::Unsupported(_))));
    }

    #[test]
    fn cut_header_falls_back() {
        let cut = &LSBF_MONO[..50];
        let mut src = SliceSource::new(cut);
        assert!(matches!(probe(&mut src), Err(Error::Unsupported(_))));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let mut src = SliceSource::new(&bytes);
            let _ = probe(&mut src);
        }
    }
}
