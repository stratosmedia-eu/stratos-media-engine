// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Alex Beregszaszi
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the TTA probe, 2026-10-30.
// Derived from: ffmpeg/libavformat/tta.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/tta.c @ 1041abdc962f

//! The TTA probe: what `tta_probe` and `tta_read_header` make of a True Audio file, with the stream format and layout
//! the TTA decoder reports.
//!
//! **Served:** a `TTA1` header of version 1 with 1 to 16 channels, 8, 16 or 24 bits and a rate up to 8388607 Hz (the decoder's
//! limits), its whole seek table with both CRCs right, frames that all lie in the file, and an optional APEv2 tag of text items at the end
//! ([`crate::apetag::read_tail_tags`]). **Falls back** ([`Error::Unsupported`] with the reason): version 2 (encrypted), other
//! depths, a layout the decoder names with no layout (5 channels) or none this reader names, a cut seek table or frames that run
//! past the end of the file, an ID3v1 tag (FFmpeg reads it first), and an APE tag FFmpeg refuses or with a cover.

use crate::apetag;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::tta_header;

/// The header and the table CRC around the seek table.
const HEADER_BYTES: u64 = 22;
/// The decoder's largest sample rate (`tta_decode_init`).
const MAX_DECODER_RATE: u32 = 0x7F_FFFF;
/// An ID3v1 tag's size.
const ID3V1_BYTES: u64 = 128;
/// `tta_channel_layouts` by channel count 2 to 8 (the decoder's masks; 5 channels have none).
const LAYOUT_MASKS: [u64; 7] = [0x3, 0xb, 0x33, 0, 0x3f, 0x13f, 0x6cf];

/// CRC-32 of `av_crc(AV_CRC_32_IEEE_LE, UINT32_MAX, ..) ^ UINT32_MAX` (the ordinary zlib CRC-32): ffprobe checks the header's and the
/// seek table's (`AV_EF_CRCCHECK` is on by default) and refuses a file whose CRC is wrong.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc ^ u32::MAX
}

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes a TTA file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < HEADER_BYTES + 8 {
        return unsupported("a file too short for the TTA probe");
    }
    // The header is 22 bytes; the seek table follows and its length comes from the header.
    let mut head = vec![0u8; usize::try_from(HEADER_BYTES).unwrap_or(22)];
    source.read_exact_at(0, &mut head)?;
    if !tta_header::probe(&head) {
        return unsupported("not a TTA file FFmpeg detects");
    }
    // `tta_read_header`: frames of `rate * 256 / 245` samples, the last one shorter.
    let le32 = |at: usize| {
        head.get(at..at + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let (rate, total) = (le32(10), le32(14));
    let Some(frame_size) = rate.checked_mul(256).map(|v| v / 245).filter(|&v| v > 0) else {
        return unsupported("a TTA header FFmpeg refuses");
    };
    let total_frames = u64::from(total / frame_size) + u64::from(total % frame_size != 0);
    let table_bytes = total_frames * 4 + 4;
    if HEADER_BYTES + table_bytes > len {
        return unsupported("a cut seek table");
    }
    let mut prefix = vec![0u8; usize::try_from(HEADER_BYTES + table_bytes).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    let Ok(header) = tta_header::parse(&prefix) else {
        return unsupported("a TTA header or seek table FFmpeg refuses");
    };

    let stored = |at: usize| {
        prefix
            .get(at..at + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)
    };
    let table_at = usize::try_from(HEADER_BYTES).unwrap_or(22);
    let table_end = prefix.len().saturating_sub(4);
    if stored(18) != Some(crc32(prefix.get(..18).unwrap_or_default()))
        || stored(table_end) != Some(crc32(prefix.get(table_at..table_end).unwrap_or_default()))
    {
        return unsupported("a header or seek table with a wrong CRC (ffprobe refuses the file)");
    }
    if header.version != 1 {
        return unsupported("an encrypted TTA stream (version 2)");
    }
    if header.channels == 0 || header.channels > 16 || header.sample_rate > MAX_DECODER_RATE {
        return unsupported("channels or a sample rate the decoder refuses");
    }
    let sample_fmt = match header.bits_per_sample.div_ceil(8) {
        1 => "u8",
        2 => "s16",
        3 => "s32",
        _ => return unsupported("a sample depth the decoder refuses"),
    };
    let channel_layout = match header.channels {
        1 => None,
        2..=8 => {
            let mask = LAYOUT_MASKS.get(usize::from(header.channels) - 2).copied().unwrap_or(0);
            if mask == 0 {
                None
            } else if let Some(name) = crate::channel_layout::named(mask) {
                Some(name)
            } else {
                return unsupported("a decoder layout this reader does not name");
            }
        }
        _ => None,
    };
    // Every frame of the seek table lies in the file, before an APE tag if there is one.
    let frames_end = HEADER_BYTES + table_bytes + header.frame_sizes.iter().map(|&s| u64::from(s)).sum::<u64>();
    let tags = apetag::read_tail_tags(source, len)?;
    if frames_end > len {
        return unsupported("frames that run past the end of the file");
    }
    if tags.entries.is_empty() && len >= ID3V1_BYTES {
        let mut id3 = [0u8; 3];
        source.read_exact_at(len - ID3V1_BYTES, &mut id3)?;
        if &id3 == b"TAG" {
            return unsupported("an ID3v1 tag");
        }
    }

    let samples = u64::from(header.total_samples);
    let rate = header.sample_rate;
    let Some(duration_us) = TimeValue::new(samples, rate).in_units(1_000_000) else {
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
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::Tta,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(rate),
        channels: Some(u32::from(header.channels)),
        channel_layout,
        level: None,
        bits_per_raw_sample: Some(u32::from(header.bits_per_sample)),
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue {
            ticks: samples,
            time_base,
        }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: None,
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: crate::codec_long_name::long_name(&CodecId::Tta).unwrap_or_default(),
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(samples),
            extradata_size: 22,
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
            container: Container::Tta,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(80),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: tags.entries,
            tags_complete: tags.complete,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: HEADER_BYTES + table_bytes + u64::from(header.frame_sizes.first().copied().unwrap_or(0)) * 2,
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const MONO: &[u8] = include_bytes!("../tests/fixtures/tta/tta_s20_u8_mono_8k.tta");
    const TAGGED: &[u8] = include_bytes!("../tests/fixtures/tta/tta_s20_ape_tags.tta");
    const QUAD: &[u8] = include_bytes!("../tests/fixtures/tta/tta_s20_quad_44k.tta");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_rate_depth_format_and_the_decoders_layout() {
        let result = probed(MONO);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Tta, Some(80))
        );
        let stream = result.streams.first().expect("one stream");
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.channel_layout),
            (Some(8000), Some(1), None)
        );
        assert_eq!(stream.bits_per_raw_sample, Some(8));
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.sample_fmt), Some("u8"));
        assert_eq!(
            probed(QUAD).streams.first().and_then(|s| s.channel_layout),
            Some("quad")
        );
    }

    #[test]
    fn ape_items_become_format_tags() {
        let keys: Vec<String> = probed(TAGGED).format.tags.into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["title", "artist", "encoder"]);
    }

    #[test]
    fn a_flipped_header_byte_a_cut_table_and_other_data_are_unsupported() {
        let mut flipped = MONO.to_vec();
        if let Some(byte) = flipped.get_mut(14) {
            *byte ^= 1;
        }
        assert!(matches!(
            probe(&mut SliceSource::new(&flipped)),
            Err(Error::Unsupported(text)) if text.contains("CRC")
        ));
        assert!(probe(&mut SliceSource::new(&MONO[..26])).is_err());
        assert!(probe(&mut SliceSource::new(b"TTA1")).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for bytes in [MONO, TAGGED] {
            for cut in 0..bytes.len().min(300) {
                let _ = probe(&mut SliceSource::new(bytes.get(..cut).unwrap_or_default()));
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO[..22].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
