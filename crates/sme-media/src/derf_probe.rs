// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. Modified: ported the Xilam DERF probe rules to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/derf.c @ 1041abdc962f

//! The Xilam DERF probe: what `derf_probe` and `derf_read_header` make of an `.adp` file with DPCM.
//!
//! **Served:** a DERF file ([`derf_header::parse`]) with one or two channels and a non-zero data size. The codec is
//! `derf_dpcm` (`s16`, `bits_per_sample` 8, `channel_layout` `mono` or `stereo`, 22050 Hz). The reader sets the stream's
//! duration itself, to the data size divided by the channel count (integer division, in ticks of `1/22050` s), so the
//! duration does not depend on the bytes in the file. The bit rate is `22050 * 8 * channels`. **Falls back**
//! ([`Error::Unsupported`] with the reason): a data size of zero (ffprobe prints no duration) and a header the reader refuses.

use crate::codec::CodecId;
use crate::derf_header::{self, SAMPLE_RATE};
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

/// Bits per sample of the DPCM (`bits_per_coded_sample` 8 in ffprobe's output).
const BITS_PER_SAMPLE: u64 = 8;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes a DERF file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`derf_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let header_len = derf_header::HEADER_SIZE as u64;
    if len < header_len {
        return unsupported("a file too short for the DERF header");
    }
    let mut head = [0u8; derf_header::HEADER_SIZE];
    source.read_exact_at(0, &mut head)?;
    if derf_header::probe_score(&head) == 0 {
        return unsupported("a DERF header the reader's probe refuses");
    }
    let header = derf_header::parse(&head)?;
    if header.data_size == 0 {
        return unsupported("a DERF data size of zero");
    }
    // The reference's stream bit rate comes from the packets it reads: with no audio byte after the header it prints none
    // (measured: `hdr_only`, `stereo_hdr_only`), and the probe does not model that, so the file goes to ffprobe.
    if len <= header_len {
        return unsupported("no DERF audio after the header: the reference leaves the stream bit rate unset");
    }
    let ticks = u64::from(header.duration_samples);
    let Some(duration_us) = TimeValue::new(ticks, SAMPLE_RATE).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    let bit_rate = u64::from(SAMPLE_RATE) * BITS_PER_SAMPLE * u64::from(header.channels);
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational {
        num: 1,
        den: u64::from(SAMPLE_RATE),
    };
    let codec = CodecId::DerfDpcm;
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
            bits_per_sample: BITS_PER_SAMPLE as u32,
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
            container: Container::Derf,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(derf_header::PROBE_SCORE)),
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

    const MONO: &[u8] = include_bytes!("../tests/fixtures/derf/mono_4096.adp");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/derf/stereo_4096.adp");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_declared_size_gives_the_duration_not_the_file() {
        let result = probed(MONO);
        assert_eq!(result.format.container, Container::Derf);
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::DerfDpcm));
        assert_eq!((stream.sample_rate, stream.channels), (Some(22050), Some(1)));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(4096));
        assert_eq!(stream.bit_rate, Some(176_400));
    }

    #[test]
    fn a_stereo_file_halves_the_ticks_and_doubles_the_bit_rate() {
        let stream = probed(STEREO).streams.into_iter().next().expect("one stream");
        assert_eq!((stream.channels, stream.bit_rate), (Some(2), Some(352_800)));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(2048));
    }

    #[test]
    fn a_zero_data_size_is_left_to_ffprobe() {
        let mut empty = MONO[..12].to_vec();
        empty[8..12].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&empty)),
            Err(Error::Unsupported(text)) if text.contains("zero")
        ));
    }

    #[test]
    fn a_header_with_no_audio_is_left_to_ffprobe() {
        // The reference prints no stream bit rate without a packet: a declared size with no data after the header.
        assert!(matches!(
            probe(&mut SliceSource::new(&MONO[..12])),
            Err(Error::Unsupported(text)) if text.contains("bit rate unset")
        ));
    }

    #[test]
    fn a_channel_count_other_than_one_or_two_is_refused() {
        let mut bad = MONO.to_vec();
        bad[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&bad)),
            Err(Error::Unsupported(text)) if text.contains("probe refuses")
        ));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MONO.len().min(64) {
            let _ = probe(&mut SliceSource::new(MONO.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_the_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO[..12].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
