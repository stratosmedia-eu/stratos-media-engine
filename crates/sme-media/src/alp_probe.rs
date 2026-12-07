// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2014 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the LEGO Racers ALP probe to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/alp.c @ 1041abdc962f

//! The LEGO Racers ALP probe: what `alp_probe` and `alp_read_header` make of a `.tun` or `.pcm` file with
//! 4-bit IMA ADPCM.
//!
//! **Served:** an ALP file ([`alp_header::parse`]) of one or two channels at a rate of 1 to 44100 Hz (the reader refuses
//! more), with at least one byte of audio after the header. The codec is `adpcm_ima_alp`, the sample format `s16`, the
//! bits per sample 4 and the time base `1/rate`. The reader sets no duration: each packet's duration is its size times 2
//! over the channel count, so the stream's duration is the audio size times 2 over the channels, in samples.
//! **Falls back** ([`Error::Unsupported`] with the reason): a rate the reader refuses, more than two channels, a header the
//! reader refuses, and a file without audio.

use crate::alp_header;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

/// The largest header the reader takes: 16 bytes, or 20 for the variant with a sample rate.
const MAX_HEADER_BYTES: usize = 20;
/// The highest sample rate the reader accepts (`alp_read_header`: a rate above 44100 is an error).
const MAX_SAMPLE_RATE: u32 = 44_100;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes an ALP file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`alp_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let prefix_len = usize::try_from(len).map_or(MAX_HEADER_BYTES, |l| l.min(MAX_HEADER_BYTES));
    let mut prefix = [0u8; MAX_HEADER_BYTES];
    let prefix = prefix.get_mut(..prefix_len).unwrap_or_default();
    source.read_exact_at(0, prefix)?;
    if alp_header::probe_score(prefix) != alp_header::PROBE_SCORE {
        return unsupported("not an ALP file FFmpeg detects");
    }
    let header =
        alp_header::parse(prefix).map_err(|_| Error::Unsupported("an ALP header this reader does not model"))?;
    if header.sample_rate == 0 || header.sample_rate > MAX_SAMPLE_RATE {
        return unsupported("an ALP sample rate the reader refuses");
    }
    if !(1..=2).contains(&header.channels) {
        return unsupported("more than two ALP channels");
    }
    if len <= header.data_offset {
        return unsupported("no ALP audio");
    }
    let audio_bytes = len - header.data_offset;
    let channels = u64::from(header.channels);
    // A byte holds two 4-bit samples; `alp_read_packet` gives each packet `size * 2 / channels` samples.
    let frames = audio_bytes * 2 / channels;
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
    let codec = CodecId::AdpcmImaAlp;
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
            1 => Some("mono"),
            _ => Some("stereo"),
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
            bits_per_sample: header.bits_per_coded_sample,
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
            container: Container::Alp,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(alp_header::PROBE_SCORE)),
            start_time: None,
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: header.data_offset + 32,
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const TUN_MONO: &[u8] = include_bytes!("../tests/fixtures/alp/h289_tun_mono.tun");
    const PCM_STEREO: &[u8] = include_bytes!("../tests/fixtures/alp/h289_pcm_st_22k.pcm");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_codec_rate_channels_and_the_packet_duration() {
        let result = probed(TUN_MONO);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Alp, Some(99))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::AdpcmImaAlp));
        assert_eq!((stream.sample_rate, stream.channels), (Some(22050), Some(1)));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(4410));
        assert_eq!(stream.bit_rate, Some(88200));
    }

    #[test]
    fn a_stereo_pcm_file_takes_its_channel_count_from_the_header() {
        let stream = probed(PCM_STEREO).streams.into_iter().next().expect("one stream");
        assert_eq!((stream.channels, stream.channel_layout), (Some(2), Some("stereo")));
    }

    #[test]
    fn a_header_only_file_and_a_rate_above_the_reader_limit_are_left_to_ffprobe() {
        assert!(matches!(
            probe(&mut SliceSource::new(&TUN_MONO[..16])),
            Err(Error::Unsupported(text)) if text.contains("no ALP audio")
        ));
        let mut fast = PCM_STEREO.to_vec();
        fast[16..20].copy_from_slice(&48_000u32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&fast)),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..TUN_MONO.len().min(300) {
            let _ = probe(&mut SliceSource::new(TUN_MONO.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = TUN_MONO[..16].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
