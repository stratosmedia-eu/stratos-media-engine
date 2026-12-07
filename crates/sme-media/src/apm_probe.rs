// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005 Mike Melanson
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the Ubisoft APM probe, 2026-11-02.
// Derived from: ffmpeg/libavformat/apm.c @ 1041abdc962f

//! The Ubisoft APM probe: what `apm_probe` and `apm_read_header` make of an `.apm` file of IMA ADPCM.
//!
//! **Served:** an APM header ([`apm_header::parse`]) of one or two channels whose stored data size is exactly the rest of the
//! file after the 100-byte header. The stream is `adpcm_ima_apm`; the duration is the reader's `data_size * 2 / channels` (the
//! header port computes it). **Falls back** ([`Error::Unsupported`] with the reason): a stored data size that is not the rest
//! of the file (cut or trailing bytes), more than two channels, and a header the reader refuses.

use crate::apm_header;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

/// The fixed header of the file: the 20-byte format and the 80-byte extradata block.
const HEADER_BYTES: u64 = 100;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes an APM file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < HEADER_BYTES {
        return unsupported("a file too short for the APM probe");
    }
    let mut prefix = vec![0u8; usize::try_from(HEADER_BYTES).unwrap_or(100)];
    source.read_exact_at(0, &mut prefix)?;
    if apm_header::probe_score(&prefix) != apm_header::PROBE_SCORE {
        return unsupported("not an APM file FFmpeg detects");
    }
    let header =
        apm_header::parse(&prefix).map_err(|_| Error::Unsupported("an APM header this reader does not model"))?;
    if header.data_offset != HEADER_BYTES {
        return unsupported("an APM header with another data offset");
    }
    if u64::from(header.data_size) != len - HEADER_BYTES {
        return unsupported("an APM data size that is not the rest of the file");
    }
    let (channels, channel_layout) = match header.channels {
        1 => (1u32, Some("mono")),
        2 => (2u32, Some("stereo")),
        _ => return unsupported("an APM channel count other than 1 or 2"),
    };
    let frames = u64::from(header.duration_samples);
    if frames == 0 {
        return unsupported("no samples");
    }
    let rate = header.sample_rate;
    let Some(duration_us) = TimeValue::new(frames, rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational {
        num: 1,
        den: u64::from(rate),
    };
    let codec = CodecId::AdpcmImaApm;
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
        channels: Some(channels),
        channel_layout,
        level: None,
        bits_per_raw_sample: None,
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
            sample_fmt: Some("s16"),
            bits_per_sample: u32::from(header.bits_per_coded_sample),
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(frames),
            // The decoder state the reader keeps (`apm_parse_extradata`): 28 bytes, as ffprobe prints it.
            extradata_size: 28,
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
            container: Container::Apm,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(apm_header::PROBE_SCORE)),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: HEADER_BYTES + 32,
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const MONO: &[u8] = include_bytes!("../tests/fixtures/apm/h284_mono_22k.apm");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/apm/h284_st_22k.apm");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_rate_channels_and_layout() {
        let result = probed(MONO);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Apm, Some(99))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::AdpcmImaApm));
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.channel_layout),
            (Some(22050), Some(1), Some("mono"))
        );
        assert_eq!(
            probed(STEREO).streams.first().and_then(|s| s.channel_layout),
            Some("stereo")
        );
    }

    #[test]
    fn a_data_size_that_is_not_the_rest_of_the_file_is_left_to_ffprobe() {
        let mut extended = MONO.to_vec();
        extended.push(0);
        assert!(matches!(
            probe(&mut SliceSource::new(&extended)),
            Err(Error::Unsupported(text)) if text.contains("not the rest of the file")
        ));
        assert!(probe(&mut SliceSource::new(b"APM")).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MONO.len().min(300) {
            let _ = probe(&mut SliceSource::new(MONO.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO[..100].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
