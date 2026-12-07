// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. Modified: ported the CRYO APC probe rules to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/apc.c @ 1041abdc962f

//! The CRYO APC probe: what `apc_probe` and `apc_read_header` make of a `.apc` file with IMA ADPCM.
//!
//! **Served:** an APC file ([`apc_header::parse`]) with a positive sample rate and at least one byte of audio after the
//! 32-byte header. The codec is `adpcm_ima_apc` (mono or stereo, `s16`, `bits_per_sample` 4, `extradata_size` 8); the
//! stream's bit rate is the header port's. The reader sets no duration and the stream has time base `1/90000`, so ffprobe
//! estimates the duration from the file size: the audio bytes after the header times 8 over the bit rate, in ticks of
//! 1/90000 s, rounded to the nearest tick. **Falls back** ([`Error::Unsupported`] with the reason): a file with no audio
//! after the header, a sample rate of zero or below, and a header the reader refuses.

use crate::apc_header;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

/// The time base ffprobe reports for an APC stream (`1/90000`): the estimate's ticks are in it.
const TIME_BASE_DEN: u64 = 90_000;
/// Bits per sample of IMA APC, the bit-rate estimate's per-sample bits (`bits_per_coded_sample` 4).
const BITS_PER_SAMPLE: u32 = 4;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The duration estimate in ticks of `1/90000`: the data bits over the bit rate, rounded to the nearest tick.
fn estimate_ticks(data_bytes: u64, bit_rate: u64) -> Option<u64> {
    let num = data_bytes.checked_mul(8)?.checked_mul(TIME_BASE_DEN)?;
    let half = bit_rate / 2;
    Some(num.checked_add(half)? / bit_rate)
}

/// Probes an APC file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`apc_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let header_len = apc_header::HEADER_SIZE as u64;
    if len < header_len {
        return unsupported("a file too short for the APC header");
    }
    let mut head = [0u8; apc_header::HEADER_SIZE];
    source.read_exact_at(0, &mut head)?;
    if apc_header::probe_score(&head) == 0 {
        return unsupported("an APC header the reader's probe refuses");
    }
    let header = apc_header::parse(&head)?;
    let Ok(rate) = u32::try_from(header.sample_rate) else {
        return unsupported("an APC sample rate of zero or below");
    };
    if rate == 0 {
        return unsupported("an APC sample rate of zero or below");
    }
    if header.data_offset >= len {
        return unsupported("no APC audio after the header");
    }
    let data_bytes = len - header.data_offset;
    let bit_rate = u64::try_from(header.bit_rate).unwrap_or(0);
    let Some(ticks) = estimate_ticks(data_bytes, bit_rate) else {
        return unsupported("a duration that does not fit");
    };
    let time_base = Rational {
        num: 1,
        den: TIME_BASE_DEN,
    };
    let Some(duration_us) = TimeValue::new(ticks, TIME_BASE_DEN as u32).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let codec = CodecId::AdpcmImaApc;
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
            sample_fmt: Some("s16"),
            bits_per_sample: BITS_PER_SAMPLE,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
            extradata_size: header.extra_data.len(),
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
            container: Container::Apc,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(apc_header::PROBE_SCORE)),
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

    const MONO: &[u8] = include_bytes!("../tests/fixtures/apc/mono_22050.apc");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/apc/stereo_22050.apc");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_codec_rate_channels_and_the_estimate() {
        let result = probed(MONO);
        assert_eq!(result.format.container, Container::Apc);
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::AdpcmImaApc));
        assert_eq!((stream.sample_rate, stream.channels), (Some(22050), Some(1)));
        // 1024 data bytes at 88200 bit/s: 8192 / 88200 s, in ticks of 1/90000 s.
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(8359));
        assert_eq!(stream.bit_rate, Some(88200));
    }

    #[test]
    fn a_stereo_file_doubles_the_bit_rate_and_halves_the_ticks() {
        let stream = probed(STEREO).streams.into_iter().next().expect("one stream");
        assert_eq!((stream.channels, stream.bit_rate), (Some(2), Some(176_400)));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(4180));
    }

    #[test]
    fn a_file_with_no_audio_after_the_header_is_left_to_ffprobe() {
        assert!(matches!(
            probe(&mut SliceSource::new(&MONO[..32])),
            Err(Error::Unsupported(text)) if text.contains("no APC audio")
        ));
    }

    #[test]
    fn a_zero_sample_rate_is_left_to_ffprobe() {
        let mut bad = MONO.to_vec();
        bad[16..20].copy_from_slice(&0i32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&bad)),
            Err(Error::Unsupported(text)) if text.contains("zero or below")
        ));
    }

    #[test]
    fn the_estimate_rounds_to_the_nearest_tick() {
        assert_eq!(estimate_ticks(1024, 88_200), Some(8359));
        assert_eq!(estimate_ticks(0, 88_200), Some(0));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MONO.len().min(200) {
            let _ = probe(&mut SliceSource::new(MONO.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_the_magic_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO[..32].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
