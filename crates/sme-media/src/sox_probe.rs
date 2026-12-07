// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Mans Rullgard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the SoX native probe, 2026-11-02.
// Derived from: ffmpeg/libavformat/soxdec.c @ 1041abdc962f

//! The SoX native probe: what `sox_probe` and `sox_read_header` make of a `.sox` file with 32-bit PCM.
//!
//! **Served:** a SoX header ([`sox_header::parse`]) of either byte order whose sample data is a whole number of 32-bit
//! blocks, running to the end of the file. The duration is the data size over the block align (the header's sample count
//! is not used, as the reference does not use it). The comment becomes the `comment` format tag when it is UTF-8.
//! **Falls back** ([`Error::Unsupported`] with the reason): a file whose data does not end on a block, a comment that is
//! not UTF-8, and a header longer than 64 KiB.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::sox_header;
use crate::tag_list::TagList;

/// The largest header read (a comment is part of it). A larger header goes to ffprobe (security.md "limits on everything").
const MAX_HEADER_BYTES: u64 = 64 * 1024;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes a SoX native file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < 32 {
        return unsupported("a file too short for the SoX probe");
    }
    let mut prefix = vec![0u8; usize::try_from(len.min(MAX_HEADER_BYTES)).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    if sox_header::probe_score(&prefix) != sox_header::PROBE_MAX {
        return unsupported("not a SoX file FFmpeg detects");
    }
    let header =
        sox_header::parse(&prefix).map_err(|_| Error::Unsupported("a SoX header this reader does not model"))?;
    let (codec, sample_fmt) = match header.codec_name {
        "pcm_s32le" => (CodecId::PcmS32le, "s32"),
        "pcm_s32be" => (CodecId::PcmS32be, "s32"),
        _ => return unsupported("a SoX codec other than 32-bit PCM"),
    };
    let Ok(comment) = std::str::from_utf8(header.comment) else {
        return unsupported("a SoX comment that is not UTF-8");
    };
    if header.data_offset > len {
        return unsupported("a SoX header that runs past the end of the file");
    }
    let block = u64::from(header.block_align);
    let data_size = len - header.data_offset;
    if data_size == 0 || data_size % block != 0 {
        return unsupported("sample data that is not a whole number of blocks");
    }
    let frames = data_size / block;
    let rate = header.sample_rate;
    let Some(duration_us) = TimeValue::new(frames, rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let mut tags = TagList::default();
    if !comment.is_empty() {
        tags.set("comment", comment.to_owned());
    }
    let time_base = Rational {
        num: 1,
        den: u64::from(rate),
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
        channel_layout: None,
        level: None,
        bits_per_raw_sample: Some(32),
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue {
            ticks: frames,
            time_base,
        }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(header.bit_rate),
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
            sample_fmt: Some(sample_fmt),
            bits_per_sample: 32,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(frames),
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
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Sox,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(100),
            start_time: None,
            tags: tags.entries,
            tags_complete: tags.complete,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: header.data_offset.saturating_add(block.max(1) * 32),
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const S32: &[u8] = include_bytes!("../tests/fixtures/sox/h278_s32le_8k.sox");
    const COMMENT: &[u8] = include_bytes!("../tests/fixtures/sox/h278_s32le_comment.sox");
    const BIG_ENDIAN: &[u8] = include_bytes!("../tests/fixtures/sox/h278_s32be_8k.sox");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_rate_channels_depth_and_byte_order() {
        let result = probed(S32);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Sox, Some(100))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::PcmS32le));
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.bits_per_raw_sample),
            (Some(8000), Some(1), Some(32))
        );
        assert!(
            probed(BIG_ENDIAN)
                .streams
                .first()
                .is_some_and(|s| matches!(s.codec, CodecId::PcmS32be))
        );
    }

    #[test]
    fn the_comment_is_the_comment_tag() {
        assert!(probed(S32).format.tags.is_empty());
        let tags = probed(COMMENT).format.tags;
        assert_eq!(tags, vec![("comment".to_owned(), "Hello SoX".to_owned())]);
    }

    #[test]
    fn data_that_is_not_whole_blocks_or_a_comment_that_is_not_utf8_is_left_to_ffprobe() {
        let cut = S32.get(..S32.len() - 2).unwrap_or_default();
        assert!(matches!(
            probe(&mut SliceSource::new(cut)),
            Err(Error::Unsupported(text)) if text.contains("whole number of blocks")
        ));
        let mut bad = COMMENT.to_vec();
        let at = bad.windows(9).position(|w| w == b"Hello SoX").unwrap_or(0);
        if let Some(byte) = bad.get_mut(at) {
            *byte = 0xff;
        }
        assert!(matches!(
            probe(&mut SliceSource::new(&bad)),
            Err(Error::Unsupported(text)) if text.contains("UTF-8")
        ));
        assert!(probe(&mut SliceSource::new(b".SoX")).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..COMMENT.len().min(300) {
            let _ = probe(&mut SliceSource::new(COMMENT.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = S32[..40].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
