// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005 Richard Loflin
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the Audio Stream (AST) probe, 2026-11-02.
// Derived from: ffmpeg/libavformat/astdec.c @ 1041abdc962f

//! The Audio Stream (AST) probe: what `ast_probe` and `ast_read_header` make of an `.ast` file with 16-bit planar PCM.
//!
//! **Served:** an `STRM` header ([`ast_header::parse`]) whose codec tag is the planar big-endian PCM tag (`1`), with 16 bits
//! per sample, one to eight channels and a positive rate. The duration is the header's sample count. **Falls back**
//! ([`Error::Unsupported`] with the reason): the ADPCM tag (`0`), any other tag, another depth, a header the reader refuses.

use crate::ast_header;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes an AST file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < ast_header::DATA_OFFSET {
        return unsupported("a file too short for the AST probe");
    }
    let mut prefix = vec![0u8; usize::try_from(ast_header::DATA_OFFSET).unwrap_or(64)];
    source.read_exact_at(0, &mut prefix)?;
    if ast_header::probe_score(&prefix) != ast_header::PROBE_STRONG {
        return unsupported("an AST file FFmpeg does not detect");
    }
    let header =
        ast_header::parse(&prefix).map_err(|_| Error::Unsupported("an AST header this reader does not model"))?;
    if header.codec_tag != 1 || header.codec_name != Some("pcm_s16be_planar") || header.bits_per_sample != 16 {
        return unsupported("an AST codec other than 16-bit planar PCM");
    }
    if header.channels == 0 {
        return unsupported("no channels");
    }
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
    let codec = CodecId::PcmS16bePlanar;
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
        channels: Some(u32::from(header.channels)),
        channel_layout: match header.channels {
            2 => Some("stereo"),
            4 => Some("4.0"),
            _ => None,
        },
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
        bit_rate: Some(u64::from(rate) * u64::from(header.channels) * 16),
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
            sample_fmt: Some("s16p"),
            bits_per_sample: 16,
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
            container: Container::Ast,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(ast_header::PROBE_STRONG)),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: ast_header::DATA_OFFSET,
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const MONO: &[u8] = include_bytes!("../tests/fixtures/ast/h282_mono_22k.ast");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/ast/h282_st_22k.ast");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_rate_channels_and_layout() {
        let result = probed(MONO);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Ast, Some(66))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::PcmS16bePlanar));
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.channel_layout),
            (Some(22050), Some(1), None)
        );
        assert_eq!(
            probed(STEREO).streams.first().and_then(|s| s.channel_layout),
            Some("stereo")
        );
    }

    #[test]
    fn the_adpcm_tag_is_left_to_ffprobe() {
        let mut adpcm = MONO.to_vec();
        if let Some(word) = adpcm.get_mut(8..12) {
            word.copy_from_slice(&[0, 0, 0, 0]);
        }
        assert!(matches!(
            probe(&mut SliceSource::new(&adpcm)),
            Err(Error::Unsupported(_))
        ));
        assert!(probe(&mut SliceSource::new(b"STRM")).is_err());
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
            let mut data = MONO[..64].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
