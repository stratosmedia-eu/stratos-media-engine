// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the Berkeley/IRCAM/CARL probe, 2026-11-02.
// Derived from: ffmpeg/libavformat/ircamdec.c @ 1041abdc962f

//! The Berkeley/IRCAM/CARL probe: what `ircam_probe` and `ircam_read_header` make of a `.sf` or `.ircam` file with PCM.
//!
//! **Served:** an IRCAM header ([`ircam_header::parse`]) with one of the PCM codecs of its table (8-bit signed, 16, 24 and
//! 32-bit integer, 32 and 64-bit float, A-law and µ-law, either byte order), whose sample data is a whole number of blocks and
//! runs to the end of the file. The duration is the data size over the block align. **Falls back**
//! ([`Error::Unsupported`] with the reason): a file whose data does not end on a block, a rate or channel count the reader
//! refuses, and a header that is not the two byte patterns the probe looks for.

use crate::codec::CodecId;
use crate::ircam_header;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codec, its sample format, its bits per sample and whether ffprobe prints the raw depth, for an IRCAM codec name.
fn codec_of(name: &str) -> Option<(CodecId, &'static str, u32, bool)> {
    Some(match name {
        "pcm_s8" => (CodecId::PcmS8, "u8", 8, false),
        "pcm_s16le" => (CodecId::PcmS16le, "s16", 16, false),
        "pcm_s16be" => (CodecId::PcmS16be, "s16", 16, false),
        "pcm_s24le" => (CodecId::PcmS24le, "s32", 24, true),
        "pcm_s24be" => (CodecId::PcmS24be, "s32", 24, true),
        "pcm_s32le" => (CodecId::PcmS32le, "s32", 32, true),
        "pcm_s32be" => (CodecId::PcmS32be, "s32", 32, true),
        "pcm_f32le" => (CodecId::PcmF32le, "flt", 32, false),
        "pcm_f32be" => (CodecId::PcmF32be, "flt", 32, false),
        "pcm_f64le" => (CodecId::PcmF64le, "dbl", 64, false),
        "pcm_f64be" => (CodecId::PcmF64be, "dbl", 64, false),
        "pcm_alaw" => (CodecId::PcmAlaw, "s16", 8, false),
        "pcm_mulaw" => (CodecId::PcmMulaw, "s16", 8, false),
        _ => return None,
    })
}

/// Probes an IRCAM file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < ircam_header::HEADER_LEN {
        return unsupported("a file too short for the IRCAM probe");
    }
    let mut prefix = vec![0u8; usize::try_from(ircam_header::HEADER_LEN).unwrap_or(1024)];
    source.read_exact_at(0, &mut prefix)?;
    if ircam_header::probe_score(&prefix) != ircam_header::PROBE_SCORE {
        return unsupported("an IRCAM header FFmpeg does not detect");
    }
    let header =
        ircam_header::parse(&prefix).map_err(|_| Error::Unsupported("an IRCAM header this reader does not model"))?;
    let Some((codec, sample_fmt, codec_bits, raw_bits)) = codec_of(header.codec_name) else {
        return unsupported("an IRCAM codec other than PCM");
    };
    if header.data_offset != len.min(header.data_offset) || header.data_offset > len {
        return unsupported("an IRCAM header that runs past the end of the file");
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
        bits_per_raw_sample: raw_bits.then_some(codec_bits),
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
        bit_rate: Some(u64::from(rate) * block * 8),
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
            bits_per_sample: codec_bits,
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
            container: Container::Ircam,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(ircam_header::PROBE_SCORE)),
            start_time: None,
            tags: Vec::new(),
            tags_complete: true,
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

    const S16: &[u8] = include_bytes!("../tests/fixtures/ircam/h279_s16le_8k.sf");
    const BIG_ENDIAN: &[u8] = include_bytes!("../tests/fixtures/ircam/h279_be_s16_8k.sf");
    const S24: &[u8] = include_bytes!("../tests/fixtures/ircam/h279_s24le_st.sf");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_codec_rate_channels_and_depth() {
        let result = probed(S16);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Ircam, Some(75))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::PcmS16le));
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.codec_tag),
            (Some(8000), Some(1), 0)
        );
        assert!(
            probed(BIG_ENDIAN)
                .streams
                .first()
                .is_some_and(|s| matches!(s.codec, CodecId::PcmS16be))
        );
        assert_eq!(
            probed(S24).streams.first().and_then(|s| s.bits_per_raw_sample),
            Some(24)
        );
    }

    #[test]
    fn data_that_is_not_whole_blocks_is_left_to_ffprobe() {
        let mut extended = S16.to_vec();
        extended.push(0);
        assert!(matches!(
            probe(&mut SliceSource::new(&extended)),
            Err(Error::Unsupported(text)) if text.contains("whole number of blocks")
        ));
        assert!(probe(&mut SliceSource::new(&S16[..100])).is_err());
        assert!(probe(&mut SliceSource::new(b"d\xa3")).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..S16.len().min(1100) {
            let _ = probe(&mut SliceSource::new(S16.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = S16[..1024].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
