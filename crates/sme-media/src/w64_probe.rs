// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) 2009 Daniel Verkamp
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the Sony Wave64 probe, 2026-11-02.
// Derived from: ffmpeg/libavformat/wavdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/w64.c @ 1041abdc962f

//! The Sony Wave64 probe: what `w64_probe` and `w64_read_header` make of a `.w64` file with PCM.
//!
//! **Served:** a Wave64 file ([`w64_header::parse`]) whose `fmt ` chunk names one of the PCM codecs of [`crate::wav_probe`]
//! (8-bit unsigned, 16, 24 and 32-bit integer, 32 and 64-bit float), with the block align and the stated depth of that
//! codec, no extra format bytes, a layout from an extensible mask that counts the channels, no `fact` chunk, no
//! `summarylist` chunk, and a data chunk that ends exactly at the end of the file. **Falls back**
//! ([`Error::Unsupported`] with the reason): every other codec (A-law, µ-law, ADPCM), a `fact` chunk, a `summarylist`
//! (its text tags are not read here), a data chunk that does not end at the end of the file, and a header longer than
//! the prefix this probe reads.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::w64_header;
use crate::wav_probe::pcm;

/// The largest header read: a Wave64 header with its `fmt ` and `data` chunk heads is far below this. A file whose data
/// chunk starts beyond it goes to ffprobe (security.md "limits on everything").
const MAX_HEADER_BYTES: u64 = 64 * 1024;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// `WAVE_FORMAT_EXTENSIBLE`: the format tag of an extensible `fmt ` chunk.
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// Probes a Wave64 file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < 40 {
        return unsupported("a file too short for the Wave64 probe");
    }
    let mut prefix = vec![0u8; usize::try_from(len.min(MAX_HEADER_BYTES)).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    if w64_header::probe_score(&prefix) != w64_header::PROBE_SCORE {
        return unsupported("not a Wave64 file FFmpeg detects");
    }
    let header =
        w64_header::parse(&prefix).map_err(|_| Error::Unsupported("a Wave64 header this reader does not model"))?;
    if w64_header::has_summarylist(&prefix) {
        return unsupported("a Wave64 summarylist (its tags are not read)");
    }
    if header.duration.is_some() {
        return unsupported("a Wave64 fact chunk");
    }
    let wave = &header.format;
    let Some((codec, sample_fmt, codec_bits)) = wave.codec_name.and_then(pcm) else {
        return unsupported("a codec other than uncompressed PCM");
    };
    if header.data_end != len {
        return unsupported("a data chunk that does not end at the end of the file");
    }
    let channels = u64::from(wave.channels);
    if channels == 0 || wave.sample_rate == 0 {
        return unsupported("no channels or no sample rate");
    }
    let bytes_per_sample = codec_bits / 8;
    if u64::from(header.block_align) != channels * bytes_per_sample || !wave.extra_data.is_empty() {
        return unsupported("a block alignment or extra format bytes that FFmpeg treats specially");
    }
    let stated_bits = wave.valid_bits.filter(|&v| v != 0).unwrap_or(wave.bits_per_sample);
    if u64::from(stated_bits) != codec_bits {
        return unsupported("a stated sample depth different from the codec's");
    }
    let channel_layout = match wave.channel_mask {
        Some(mask) if mask != 0 && mask.count_ones() == u32::from(wave.channels) => {
            match crate::channel_layout::named(u64::from(mask)) {
                Some(name) => Some(name),
                None => return unsupported("a channel mask that names no layout"),
            }
        }
        _ => None,
    };
    // The sample count is the data size over the block align, rounded to the nearest block (measured on the reference).
    let data_size = header.data_end.saturating_sub(header.data_offset);
    let block = u64::from(header.block_align);
    let sample_count = (data_size + block / 2) / block;
    if sample_count == 0 {
        return unsupported("no samples");
    }
    let rate = wave.sample_rate;
    let Some(duration_us) = TimeValue::new(sample_count, rate).in_units(1_000_000) else {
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
    let raw_bits = matches!(codec, CodecId::PcmS24le | CodecId::PcmS32le).then_some(codec_bits as u32);
    // An extensible `fmt ` gives the tag of its sub-format GUID (`AV_RL32` of its first four bytes), not 0xFFFE.
    let codec_tag = match wave.sub_format_guid {
        Some(guid) if wave.format_tag == WAVE_FORMAT_EXTENSIBLE => {
            u32::from_le_bytes([guid[0], guid[1], guid[2], guid[3]])
        }
        _ => u32::from(wave.format_tag),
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
        channels: Some(u32::from(wave.channels)),
        channel_layout,
        level: None,
        bits_per_raw_sample: raw_bits,
        nal_length_size: None,
        codec_tag,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue {
            ticks: sample_count,
            time_base,
        }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(u64::from(wave.byte_rate) * 8),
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
            bits_per_sample: u32::try_from(codec_bits).unwrap_or(0),
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(sample_count),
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
            container: Container::W64,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(100),
            start_time: None,
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: header
                .data_offset
                .saturating_add(u64::from(header.block_align).max(1) * 32),
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const S16: &[u8] = include_bytes!("../tests/fixtures/w64/s16_8k.w64");
    const S24_51: &[u8] = include_bytes!("../tests/fixtures/w64/s24.w64");
    const TAGGED: &[u8] = include_bytes!("../tests/fixtures/w64/tagged.w64");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_fmt_chunk_gives_codec_rate_channels_and_depth() {
        let result = probed(S16);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::W64, Some(100))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::PcmS16le));
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.codec_tag),
            (Some(8000), Some(1), 1)
        );
        assert_eq!(stream.bits_per_raw_sample, None);
        assert_eq!(
            probed(S24_51).streams.first().and_then(|s| s.bits_per_raw_sample),
            Some(24)
        );
    }

    #[test]
    fn an_extensible_fmt_chunk_takes_the_tag_of_its_sub_format() {
        assert_eq!(probed(S24_51).streams.first().map(|s| s.codec_tag), Some(1));
    }

    #[test]
    fn a_file_without_tags_has_no_format_tags() {
        assert!(probed(TAGGED).format.tags.is_empty());
    }

    #[test]
    fn a_cut_or_extended_file_and_a_summarylist_are_left_to_ffprobe() {
        let mut extended = S16.to_vec();
        extended.extend_from_slice(&[0; 64]);
        let cut = S16.get(..S16.len() - 100).unwrap_or_default().to_vec();
        for bytes in [extended, cut] {
            assert!(matches!(
                probe(&mut SliceSource::new(&bytes)),
                Err(Error::Unsupported(text)) if text.contains("end of the file")
            ));
        }
        let data_at = S16.windows(4).position(|w| w == b"data").unwrap_or(0);
        let mut with_list = S16[..data_at].to_vec();
        with_list.extend_from_slice(&[
            0xBC, 0x94, 0x5F, 0x92, 0x5A, 0x52, 0xD2, 0x11, 0x86, 0xDC, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
        ]);
        with_list.extend_from_slice(&28u64.to_le_bytes());
        with_list.extend_from_slice(b"abcd");
        with_list.extend_from_slice(&S16[data_at..]);
        assert!(probe(&mut SliceSource::new(&with_list)).is_err());
        assert!(probe(&mut SliceSource::new(b"riff")).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..S16.len().min(300) {
            let _ = probe(&mut SliceSource::new(S16.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = S16[..40].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
