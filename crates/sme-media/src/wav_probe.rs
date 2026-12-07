// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) 2009 Daniel Verkamp
// Copyright (c) 2000 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the WAV probe, 2026-10-30.
// Derived from: ffmpeg/libavformat/wavdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/riffdec.c @ 1041abdc962f

//! The WAV probe: what `wav_probe` and `wav_read_header` make of a RIFF/WAVE file with uncompressed PCM.
//!
//! **Served:** a `RIFF` file whose chunks are one `fmt ` (8, 16, 24 and 32-bit integer PCM, 32 and 64-bit float, in a plain
//! or an extensible header whose mask names the channels), one `data` that lies inside the file, any number of `LIST INFO`
//! lists (before or after the data) and chunks FFmpeg skips. The duration is the data size over the sample size; ffprobe
//! prints no start time for WAV. **Falls back** ([`Error::Unsupported`] with the reason): RIFX, RF64 and BW64, every other
//! codec, a second `fmt `, a `bext`, `cue `, `ID3 ` or `XMA2`/`SMV0` chunk, an INFO list FFmpeg reads partly or whose
//! values are empty or not UTF-8, a `data` chunk that runs past the end of the file or has no size, a block alignment other
//! than the sample size, extra bytes in the format, a layout mask that names no layout, and data that looks like
//! IEC 61937 (`set_spdif`).

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::riff::info::{convert_keys, read_info};
use crate::riff::wave_format;
use crate::source::ByteSource;
use crate::tag_list::TagList;

/// Most chunks walked.
const MAX_CHUNKS: usize = 4096;
/// Largest `fmt ` chunk read.
const MAX_FMT_BYTES: u64 = 1 << 16;
/// Largest `LIST` read (INFO tags of a few hundred bytes are usual).
const MAX_LIST_BYTES: u64 = 1 << 20;
/// The bytes of the data `set_spdif` looks at for the IEC 61937 sync words.
const SPDIF_WINDOW: usize = 8192;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The PCM codecs: codec, `sample_fmt`, bits per sample of the codec.
pub(crate) fn pcm(name: &str) -> Option<(CodecId, &'static str, u64)> {
    Some(match name {
        "pcm_u8" => (CodecId::PcmU8, "u8", 8),
        "pcm_s16le" => (CodecId::PcmS16le, "s16", 16),
        "pcm_s24le" => (CodecId::PcmS24le, "s32", 24),
        "pcm_s32le" => (CodecId::PcmS32le, "s32", 32),
        "pcm_f32le" => (CodecId::PcmF32le, "flt", 32),
        "pcm_f64le" => (CodecId::PcmF64le, "dbl", 64),
        _ => return None,
    })
}

/// Probes a WAV file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let mut head = [0u8; 12];
    if len < 33 {
        return unsupported("a file too short for the WAV probe");
    }
    source.read_exact_at(0, &mut head)?;
    if head.get(..4) != Some(b"RIFF".as_slice()) || head.get(8..12) != Some(b"WAVE".as_slice()) {
        return unsupported("RIFX, RF64, BW64 or another RIFF form");
    }

    let mut fmt_bytes: Vec<u8> = Vec::new();
    let mut data: Option<(u64, u64)> = None;
    let mut tags = TagList::default();
    let mut position = 12u64;
    for _ in 0..MAX_CHUNKS {
        if position.saturating_add(8) > len {
            break;
        }
        let mut chunk = [0u8; 8];
        source.read_exact_at(position, &mut chunk)?;
        let tag: [u8; 4] = [chunk[0], chunk[1], chunk[2], chunk[3]];
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let body = position + 8;
        let next = body.saturating_add(size).saturating_add(size & 1);
        match &tag {
            b"fmt " => {
                if !fmt_bytes.is_empty() {
                    return unsupported("a second fmt chunk");
                }
                if !(14..=MAX_FMT_BYTES).contains(&size) || body + size > len {
                    return unsupported("a fmt chunk of an unreadable size");
                }
                fmt_bytes = vec![0u8; usize::try_from(size).unwrap_or(0)];
                source.read_exact_at(body, &mut fmt_bytes)?;
            }
            b"data" => {
                if data.is_some() {
                    return unsupported("a second data chunk");
                }
                if size == 0 || size == 0xFFFF_FFFF {
                    return unsupported("a data chunk without a size");
                }
                data = Some((body, size));
            }
            b"LIST" | b"list" => {
                if !(4..=MAX_LIST_BYTES).contains(&size) || body + size > len {
                    return unsupported("a LIST chunk of an unreadable size");
                }
                let mut list = vec![0u8; usize::try_from(size).unwrap_or(0)];
                source.read_exact_at(body, &mut list)?;
                if list.get(..4) == Some(b"INFO".as_slice()) {
                    let mut read = TagList::default();
                    if read_info(list.get(4..).unwrap_or_default(), &mut read).is_err() {
                        return unsupported("an INFO list FFmpeg reads partly or whose values it cannot show");
                    }
                    for (key, value) in read.entries {
                        tags.set(&key, value);
                    }
                }
            }
            b"bext" | b"XMA2" | b"SMV0" | b"ID3 " | b"id3 " | b"cue " => {
                return unsupported("a bext, cue, ID3, XMA2 or SMV0 chunk");
            }
            _ => {}
        }
        if next >= len {
            break;
        }
        position = next;
    }
    let Some((data_offset, data_size)) = data else {
        return unsupported("no data chunk");
    };
    let wave =
        wave_format::parse(&fmt_bytes).map_err(|_| Error::Unsupported("a fmt chunk FFmpeg reads differently"))?;
    let Some((codec, sample_fmt, codec_bits)) = wave.codec_name.and_then(pcm) else {
        return unsupported("a codec other than uncompressed PCM");
    };
    if data_offset + data_size > len {
        return unsupported("a data chunk that runs past the end of the file");
    }
    let channels = u64::from(wave.channels);
    if channels == 0 || wave.sample_rate == 0 {
        return unsupported("no channels or no sample rate");
    }
    let bytes_per_sample = codec_bits / 8;
    if u64::from(wave.block_align) != channels * bytes_per_sample || !wave.extra_data.is_empty() {
        return unsupported("a block alignment or extra format bytes that FFmpeg treats specially");
    }
    // `bits_per_coded_sample` must be the codec's, else FFmpeg re-types the stream.
    let stated_bits = wave.valid_bits.filter(|&v| v != 0).unwrap_or(wave.bits_per_sample);
    if u64::from(stated_bits) != codec_bits {
        return unsupported("a stated sample depth different from the codec's");
    }
    // The layout comes from an extensible header's mask and only when it counts the stream's channels.
    let channel_layout = match wave.channel_mask {
        Some(mask) if mask != 0 && mask.count_ones() == u32::from(wave.channels) => {
            match crate::channel_layout::named(u64::from(mask)) {
                Some(name) => Some(name),
                None => return unsupported("a channel mask that names no layout"),
            }
        }
        _ => None,
    };
    // `set_spdif`: data that carries IEC 61937 sync words turns the stream into a compressed one.
    if codec == CodecId::PcmS16le {
        let mut window = vec![0u8; usize::try_from(data_size).unwrap_or(0).min(SPDIF_WINDOW)];
        source.read_exact_at(data_offset, &mut window)?;
        if window
            .windows(4)
            .any(|w| w == [0x72, 0xf8, 0x1f, 0x4e] || w == [0xf8, 0x72, 0x4e, 0x1f])
        {
            return unsupported("data that looks like IEC 61937");
        }
    }

    let sample_count = data_size * 8 / (channels * codec_bits);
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
    let TagList {
        entries: tag_entries,
        complete,
    } = convert_keys(&tags);
    let raw_bits = matches!(codec, CodecId::PcmS24le | CodecId::PcmS32le).then_some(codec_bits as u32);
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
        codec_tag: wave
            .codec_tag
            .strip_prefix("0x")
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .unwrap_or(0),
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
            container: Container::Wav,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(99),
            // ffprobe prints no start time for a WAV file.
            start_time: None,
            tags: tag_entries,
            tags_complete: complete,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: data_offset.saturating_add(u64::from(wave.block_align).max(1) * 32),
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const STEREO: &[u8] = include_bytes!("../tests/fixtures/riff/wav_pcm_s16le.wav");
    const TAGGED: &[u8] = include_bytes!("../tests/fixtures/riff/wav_info_tags.wav");
    const SURROUND: &[u8] = include_bytes!("../tests/fixtures/riff/wav_51_extensible.wav");
    const ALAW: &[u8] = include_bytes!("../tests/fixtures/riff/wav_alaw.wav");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn a_plain_file_has_no_layout_no_start_and_the_data_size_as_duration() {
        let result = probed(STEREO);
        assert_eq!(result.format.container, Container::Wav);
        assert_eq!(result.format.start_time, None);
        assert_eq!(result.format.probe_score, Some(99));
        let stream = result.streams.first().expect("one stream");
        assert_eq!(stream.codec, CodecId::PcmS16le);
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.channel_layout),
            (Some(8000), Some(1), None)
        );
        assert_eq!(stream.duration.map(|d| d.ticks), Some(1600));
        assert_eq!(stream.bit_rate, Some(128_000));
    }

    #[test]
    fn info_tags_become_generic_keys_in_file_order_and_an_extensible_mask_names_the_layout() {
        let keys: Vec<String> = probed(TAGGED).format.tags.into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            keys,
            ["artist", "comment", "copyright", "date", "genre", "title", "encoder"]
        );
        assert_eq!(
            probed(SURROUND).streams.first().and_then(|s| s.channel_layout),
            Some("5.1")
        );
    }

    #[test]
    fn compressed_codecs_cut_files_and_other_riff_forms_are_unsupported() {
        assert!(matches!(
            probe(&mut SliceSource::new(ALAW)),
            Err(Error::Unsupported(text)) if text.contains("uncompressed PCM")
        ));
        let cut = STEREO.get(..STEREO.len() - 100).unwrap_or_default();
        assert!(matches!(
            probe(&mut SliceSource::new(cut)),
            Err(Error::Unsupported(text)) if text.contains("past the end")
        ));
        let mut rifx = STEREO.to_vec();
        rifx.splice(..4, *b"RIFX");
        assert!(probe(&mut SliceSource::new(&rifx)).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for bytes in [STEREO, TAGGED, SURROUND] {
            for cut in 0..bytes.len().min(400) {
                let _ = probe(&mut SliceSource::new(bytes.get(..cut).unwrap_or_default()));
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn random_chunks_after_the_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..600)) {
            let mut data = b"RIFF\0\0\0\0WAVE".to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
