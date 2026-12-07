// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported the Sierra SOL probe rules for PCM to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/sol.c @ 1041abdc962f

//! The Sierra SOL probe: what `sol_probe` and `sol_read_header` make of a `.sol` file with PCM.
//!
//! **Served:** a SOL file ([`sol_header::parse`]) whose codec is `pcm_u8` or `pcm_s16le` (the type byte without the DPCM
//! bit), with data after the header. The stream is mono or stereo at the header's rate, `bits_per_sample` 8 or 16, the bit
//! rate is `rate * channels * bits`. The duration is the data bytes over the frame size (channels times the sample size),
//! rounded to the nearest whole frame (halves up), in ticks of `1/rate`.
//! **Falls back** ([`Error::Unsupported`] with the reason): the DPCM codec (the reference prints no duration for it), a file
//! with no data after the header, and a header the reader refuses.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::sol_header::{self, SolCodec};
use crate::source::ByteSource;

/// Bytes of the longest SOL header the probe reads: 13 bytes and one padding byte (`HEADER_BYTES` plus the padding).
const HEADER_READ: usize = 14;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes a SOL file with PCM.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`sol_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let read = usize::try_from(len.min(HEADER_READ as u64)).unwrap_or(HEADER_READ);
    let mut head = vec![0u8; read];
    source.read_exact_at(0, &mut head)?;
    if sol_header::probe_score(&head) == 0 {
        return unsupported("a SOL header the reader's probe refuses");
    }
    let header = sol_header::parse(&head)?;
    let (codec, bytes_per_sample) = match header.codec {
        SolCodec::PcmU8 => (CodecId::PcmU8, 1u64),
        SolCodec::PcmS16le => (CodecId::PcmS16le, 2u64),
        SolCodec::SolDpcm => return unsupported("SOL DPCM: the reference gives no duration for it"),
    };
    if header.data_offset >= len {
        return unsupported("no SOL data after the header");
    }
    let channels = u64::from(header.channels);
    let frame_bytes = channels * bytes_per_sample;
    let data_bytes = len - header.data_offset;
    // ffprobe's duration: the data bytes over the frame size, rounded to the nearest frame with halves going up
    // (measured: 4001 bytes of 4-byte frames give 1000, 4003 give 1001, 1025 bytes of 2-byte frames give 513, 1 byte of
    // 4-byte frames gives 0). Integer form: (2 * bytes + frame) / (2 * frame).
    let ticks = (2 * data_bytes + frame_bytes) / (2 * frame_bytes);
    let rate = header.sample_rate;
    let time_base = Rational {
        num: 1,
        den: u64::from(rate),
    };
    let Some(duration_us) = TimeValue::new(ticks, rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    let bit_rate = u64::from(rate) * channels * bytes_per_sample * 8;
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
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
        channel_layout: Some(if header.channels == 2 { "stereo" } else { "mono" }),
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
        bit_rate: Some(bit_rate),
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
            sample_fmt: Some(if bytes_per_sample == 1 { "u8" } else { "s16" }),
            bits_per_sample: (bytes_per_sample * 8) as u32,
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
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Sol,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(sol_header::PROBE_SCORE)),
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

    const MONO_U8: &[u8] = include_bytes!("../tests/fixtures/sol/m0b8d_t00.sol");
    const STEREO_S16: &[u8] = include_bytes!("../tests/fixtures/sol/m0c8d_t14.sol");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn mono_u8_has_one_byte_per_frame() {
        let stream = probed(MONO_U8).streams.into_iter().next().expect("one stream");
        assert!(matches!(stream.codec, CodecId::PcmU8));
        assert_eq!((stream.channels, stream.bit_rate), (Some(1), Some(176_400)));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(1024));
    }

    #[test]
    fn a_partial_last_frame_rounds_to_the_nearest_frame_as_ffprobe_does() {
        // 4001 bytes of 4-byte frames is 1000.25 frames: the reference gives 1000, not 1001.
        let mut header_and_data = STEREO_S16[..14].to_vec();
        header_and_data.extend(std::iter::repeat_n(0u8, 4001));
        let quarter = probed(&header_and_data).streams.into_iter().next().expect("one stream");
        assert_eq!(quarter.duration.as_ref().map(|d| d.ticks), Some(1000));
        let mut three_quarters = STEREO_S16[..14].to_vec();
        three_quarters.extend(std::iter::repeat_n(0u8, 4003));
        let rounded_up = probed(&three_quarters).streams.into_iter().next().expect("one stream");
        assert_eq!(rounded_up.duration.as_ref().map(|d| d.ticks), Some(1001));
    }

    #[test]
    fn stereo_s16_has_four_bytes_per_frame() {
        let stream = probed(STEREO_S16).streams.into_iter().next().expect("one stream");
        assert!(matches!(stream.codec, CodecId::PcmS16le));
        assert_eq!((stream.channels, stream.bit_rate), (Some(2), Some(705_600)));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(256));
    }

    #[test]
    fn dpcm_is_left_to_ffprobe() {
        let mut dpcm = MONO_U8.to_vec();
        dpcm[8] = 0x01;
        assert!(matches!(
            probe(&mut SliceSource::new(&dpcm)),
            Err(Error::Unsupported(text)) if text.contains("DPCM")
        ));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..STEREO_S16.len().min(64) {
            let _ = probe(&mut SliceSource::new(STEREO_S16.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_the_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = STEREO_S16[..14].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
