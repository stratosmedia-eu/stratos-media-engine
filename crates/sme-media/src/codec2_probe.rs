// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2017 Tomas Härdin
// Copyright (c) Stratos Contributors. Modified: ported the codec2 .c2 probe rules to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/codec2.c @ 1041abdc962f

//! The codec2 `.c2` probe: what `codec2_probe` and `codec2_read_header` make of a file, over the header port.
//!
//! **Served:** a `.c2` file ([`codec2_header::parse`]) whose audio after the 7-byte header is at least one byte, in any of the
//! nine modes. The codec is `codec2` (mono, 8000 Hz, `s16`), `bits_per_sample` 0, `extradata_size` 4 (the header's four
//! extradata bytes), no `channel_layout` beyond `mono`. The duration is the audio bytes times the mode's frame size over its
//! block align, rounded to the nearest sample (a partial last frame counts its fraction, as the reference's packets do); the
//! bit rate is the header port's. **Falls back** ([`Error::Unsupported`] with the reason): a file with no audio byte, a
//! major version other than 0, and a header the reader's probe refuses.

use crate::codec::CodecId;
use crate::codec2_header;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

/// The sample rate of every codec2 mode, the time base of the stream (`sample_rate = 8000`).
const SAMPLE_RATE: u32 = 8_000;
/// The bytes of extradata the demuxer keeps: the header's four bytes after the magic (`CODEC2_EXTRADATA_SIZE`).
const EXTRADATA_SIZE: usize = 4;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// `duration_ts`: the audio bytes times the frame size over the block align, rounded to the nearest sample.
fn duration_ticks(body: u64, frame_size: u32, block_align: u32) -> Option<u64> {
    let den = u64::from(block_align);
    let num = body.checked_mul(u64::from(frame_size))?.checked_add(den / 2)?;
    Some(num / den)
}

/// Probes a codec2 file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`codec2_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let header_len = codec2_header::HEADER_LEN;
    if len < header_len {
        return unsupported("a file too short for the codec2 header");
    }
    let mut head = [0u8; codec2_header::HEADER_LEN as usize];
    source.read_exact_at(0, &mut head)?;
    if codec2_header::probe_score(&head) != codec2_header::PROBE_SCORE {
        return unsupported("a codec2 header the reader's probe refuses");
    }
    let header = codec2_header::parse(&head)?;
    let body = len - header_len;
    if body == 0 {
        return unsupported("no codec2 audio after the header");
    }
    let ticks = duration_ticks(body, header.frame_size, header.block_align)
        .ok_or(Error::Unsupported("a codec2 duration that does not fit"))?;
    let Some(duration_us) = TimeValue::new(ticks, SAMPLE_RATE).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational {
        num: 1,
        den: u64::from(SAMPLE_RATE),
    };
    let codec = CodecId::Codec2;
    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or_default();
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(SAMPLE_RATE),
        channels: Some(1),
        channel_layout: Some("mono"),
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
        bit_rate: Some(u64::from(header.bit_rate)),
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
            sample_fmt: Some("s16"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
            extradata_size: EXTRADATA_SIZE,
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
            container: Container::Codec2,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(codec2_header::PROBE_SCORE)),
            start_time: None,
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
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

    const MODE0_TEN: &[u8] = include_bytes!("../tests/fixtures/codec2/m0_10.c2");
    const MODE3_PARTIAL_TWO: &[u8] = include_bytes!("../tests/fixtures/codec2/m3_cut_2.c2");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn whole_frames_give_frame_count_times_frame_size() {
        let result = probed(MODE0_TEN);
        assert_eq!(result.format.probe_score, Some(51));
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::Codec2));
        assert_eq!((stream.sample_rate, stream.channels), (Some(8000), Some(1)));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(1600));
        assert_eq!(stream.bit_rate, Some(3200));
        assert_eq!(result.format.bit_rate, Some(3480));
    }

    #[test]
    fn a_partial_last_frame_counts_its_fraction_rounded_to_the_nearest_sample() {
        let stream = probed(MODE3_PARTIAL_TWO)
            .streams
            .into_iter()
            .next()
            .expect("one stream");
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(1691));
    }

    #[test]
    fn a_file_with_no_audio_after_the_header_is_left_to_ffprobe() {
        assert!(matches!(
            probe(&mut SliceSource::new(&MODE0_TEN[..7])),
            Err(Error::Unsupported(text)) if text.contains("no codec2 audio")
        ));
    }

    #[test]
    fn a_minor_version_below_eight_is_left_to_ffprobe() {
        let mut old = MODE0_TEN.to_vec();
        old[4] = 7;
        assert!(matches!(
            probe(&mut SliceSource::new(&old)),
            Err(Error::Unsupported(text)) if text.contains("probe refuses")
        ));
    }

    #[test]
    fn a_mode_above_eight_is_refused() {
        let mut bad = MODE0_TEN.to_vec();
        bad[5] = 9;
        assert!(probe(&mut SliceSource::new(&bad)).is_err());
    }

    #[test]
    fn duration_rounds_to_the_nearest_sample() {
        assert_eq!(duration_ticks(36, 320, 7), Some(1646));
        assert_eq!(duration_ticks(37, 320, 7), Some(1691));
        assert_eq!(duration_ticks(75, 160, 8), Some(1500));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MODE0_TEN.len() {
            let _ = probe(&mut SliceSource::new(MODE0_TEN.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MODE0_TEN[..7].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
