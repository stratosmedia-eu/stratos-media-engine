// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the TAK probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/takdec.c @ 1041abdc962f

//! Probe implementation for TAK.
//!
//! Maps FFmpeg's `tak_read_header` into `sme probe` through the header port in [`crate::tak_header`]: the STREAMINFO block
//! gives the sample rate, the channels (named by the channel mask when the block has one), the bits per sample, the total
//! samples as the duration in 1/rate ticks, and the STREAMINFO payload as the extradata. Frames are not read.
//! Falls back to ffprobe for a file without the `tBaK` tag (ffprobe reads it as a raw stream), a file without a STREAMINFO
//! block, bits per sample other than 8, 16 or 24 (the reference's decoder refuses them), an APE tag, a LAST_FRAME block, a
//! block with a bad CRC (the reference logs it), and a file with no samples.

use crate::channel_layout;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;
use crate::tak_header;

/// The largest header read: the `tBaK` tag and the metadata blocks before the frames (the STREAMINFO and the END block).
const MAX_HEADER_BYTES: u64 = 64 * 1024;

/// Probe a TAK file using its STREAMINFO block.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let mut prefix = vec![0u8; usize::try_from(len.min(MAX_HEADER_BYTES)).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    let header =
        tak_header::parse(&prefix).map_err(|_| Error::Unsupported("a TAK header this reader does not model"))?;
    if !header.has_tag {
        return Err(Error::Unsupported("a raw TAK stream without the tBaK tag"));
    }
    let info = header
        .stream_info
        .as_ref()
        .ok_or(Error::Unsupported("a TAK file without a STREAMINFO block"))?;
    if !info.decoder_supported() {
        return Err(Error::Unsupported("a TAK sample size the reference's decoder refuses"));
    }
    if header.ape_tag.is_some() || header.ape_tag_error.is_some() {
        return Err(Error::Unsupported("a TAK file with an APE tag"));
    }
    if header.last_frame.is_some() || !header.bad_crc_blocks.is_empty() {
        return Err(Error::Unsupported(
            "a TAK file with a LAST_FRAME block or a bad block CRC",
        ));
    }
    // The reference's TAK parser and decoder take the stream parameters from the first frame's own stream info when it
    // carries one (`ff_tak_decode_frame_header`), so a first frame whose printed parameters (rate, channels, sample size,
    // channel mask) differ from the STREAMINFO block is left to ffprobe. The frame size and data type may differ freely.
    let printed = |i: &tak_header::TakStreamInfo| (i.sample_rate, i.channels, i.bits_per_sample, i.channel_mask);
    let first_frame = usize::try_from(header.data_start)
        .ok()
        .and_then(|at| prefix.get(at..))
        .unwrap_or(&[]);
    if let Ok(frame) = tak_header::decode_frame_header(first_frame)
        && frame
            .info
            .is_some_and(|frame_info| printed(&frame_info) != printed(info))
    {
        return Err(Error::Unsupported(
            "a TAK first frame whose stream info differs from STREAMINFO",
        ));
    }
    if info.samples == 0 {
        return Err(Error::Unsupported("a TAK file with no samples"));
    }

    let channels = info.output_channels();
    // `av_channel_layout_from_mask` names a standard mask; any other mask is printed as a description (`N channels (FL+FR)`),
    // which the probe's static layout names cannot hold: such files go to ffprobe.
    let channel_layout = match info.channel_mask {
        0 => None,
        mask => Some(
            channel_layout::named(u64::from(mask))
                .ok_or(Error::Unsupported("a TAK channel mask without a standard layout name"))?,
        ),
    };
    let sample_fmt = match info.bits_per_sample {
        8 => "u8p",
        16 => "s16p",
        _ => "s32p",
    };
    let time_base = Rational {
        num: 1,
        den: u64::from(info.sample_rate),
    };
    let duration = TimeValue {
        ticks: info.samples,
        time_base,
    };
    let duration_us = duration
        .in_units(1_000_000)
        .ok_or(Error::Unsupported("TAK duration does not fit in microseconds"))?;
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::Tak,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(info.sample_rate),
        channels: Some(channels),
        channel_layout,
        level: None,
        bits_per_raw_sample: Some(info.bits_per_sample),
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(duration),
        language: None,
        disposition: Disposition::default(),
        bit_rate: None,
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: "TAK (Tom's lossless Audio Kompressor)",
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(info.samples),
            extradata_size: header.extradata.len(),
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
        container: Container::Tak,
        duration: Some(TimeValue::new(duration_us, 1_000_000)),
        bit_rate: Some(format_bit_rate).filter(|&rate| rate > 0),
        probe_score: Some(50),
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

    const LAYOUT_51: &[u8] = include_bytes!("../tests/fixtures/tak/tak_51_48000_24_layout.tak");

    #[test]
    fn surround_layout_matches_the_reference() {
        // ffprobe: codec tak, 6 channels, layout 5.1, 24 bits (s32p, bits_per_raw_sample 24), duration_ts 4800000 at 48000
        let result = probe(&mut SliceSource::new(LAYOUT_51)).expect("probe");
        assert_eq!(result.format.container, Container::Tak);
        assert_eq!(result.format.format_name(), "tak");
        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::Tak);
        assert_eq!(stream.channels, Some(6));
        assert_eq!(stream.channel_layout, Some("5.1"));
        assert_eq!(stream.bits_per_raw_sample, Some(24));
        assert_eq!(
            stream.ffprobe_extra.as_ref().and_then(|e| e.duration_ts),
            Some(4_800_000)
        );
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.sample_fmt), Some("s32p"));
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("100.000000".to_string())
        );
    }

    #[test]
    fn a_raw_stream_and_a_cut_tag_are_left_to_ffprobe() {
        assert!(matches!(
            probe(&mut SliceSource::new(&LAYOUT_51[4..])),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            probe(&mut SliceSource::new(&LAYOUT_51[..10])),
            Err(Error::Unsupported(_)) | Err(Error::Malformed(_))
        ));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe(&mut SliceSource::new(&bytes));
        }
    }
}
