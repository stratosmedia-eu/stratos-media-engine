// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the Sun AU probe, 2026-11-02.
// Derived from: ffmpeg/libavformat/au.c @ 1041abdc962f

//! The Sun AU probe: what `au_probe` and `au_read_header` make of a `.au` or `.snd` file with PCM.
//!
//! **Served:** a `.snd` header ([`au_header::parse`]) with one of the PCM encodings (µ-law, 8, 16, 24, 32-bit integer,
//! 32 and 64-bit float, A-law), a data size that is known, a multiple of the block size, and that ends exactly at the end
//! of the file; the annotation's `title`, `artist`, `album`, `track` and `genre` become format tags. **Falls back**
//! ([`Error::Unsupported`] with the reason): the ADPCM encodings, an unknown data size, a data size that does not match
//! the file, a file with trailing bytes or cut short, and any header the reader refuses.

use crate::au_header;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::tag_list::TagList;

/// The fixed header (24 bytes) and the largest annotation the header reader takes (64 KiB); a larger header is refused.
const MAX_PREFIX_BYTES: u64 = 24 + 64 * 1024;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codec, its sample format and its bits per sample for an AU codec name (`au_header::parse` names them).
fn codec_of(name: &str) -> Option<(CodecId, &'static str, u32, u32)> {
    Some(match name {
        "pcm_mulaw" => (CodecId::PcmMulaw, "s16", 8, 1),
        "pcm_s8" => (CodecId::PcmS8, "u8", 8, 2),
        "pcm_s16be" => (CodecId::PcmS16be, "s16", 16, 3),
        "pcm_s24be" => (CodecId::PcmS24be, "s32", 24, 4),
        "pcm_s32be" => (CodecId::PcmS32be, "s32", 32, 5),
        "pcm_f32be" => (CodecId::PcmF32be, "flt", 32, 6),
        "pcm_f64be" => (CodecId::PcmF64be, "dbl", 64, 7),
        "pcm_alaw" => (CodecId::PcmAlaw, "s16", 8, 27),
        _ => return None,
    })
}

/// Probes a Sun AU file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < 24 {
        return unsupported("a file too short for the AU probe");
    }
    let mut prefix = vec![0u8; usize::try_from(len.min(MAX_PREFIX_BYTES)).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    if au_header::probe_score(&prefix) != 100 {
        return unsupported("an AU file FFmpeg does not detect");
    }
    let header =
        au_header::parse(&prefix).map_err(|_| Error::Unsupported("an AU header this reader does not model"))?;
    let Some((codec, sample_fmt, codec_bits, encoding)) = codec_of(header.codec_name) else {
        return unsupported("an AU encoding that is not PCM");
    };
    let Some(data_size) = header.data_size else {
        return unsupported("an AU data size that is unknown");
    };
    let data_end = header.data_offset.saturating_add(u64::from(data_size));
    if data_end != len {
        return unsupported("an AU data size that does not end at the end of the file");
    }
    if u64::from(data_size) % u64::from(header.block_align) != 0 {
        return unsupported("an AU data size that is not a whole number of blocks");
    }
    let Some(frames) = header.duration_samples.filter(|&frames| frames > 0) else {
        return unsupported("no frames");
    };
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
    let mut tags = TagList::default();
    for (key, value) in &header.metadata {
        tags.set(key, value.clone());
    }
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
        // ffprobe prints the raw depth only for the 24 and 32-bit integer encodings (as the AIFF probe does).
        bits_per_raw_sample: matches!(header.codec_name, "pcm_s24be" | "pcm_s32be").then_some(codec_bits),
        nal_length_size: None,
        codec_tag: encoding,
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
            container: Container::Au,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(100),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: tags.entries,
            tags_complete: tags.complete,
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

    const S16: &[u8] = include_bytes!("../tests/fixtures/au/s16_8k.au");
    const TAGGED: &[u8] = include_bytes!("../tests/fixtures/au/tagged.au");
    const S24: &[u8] = include_bytes!("../tests/fixtures/au/s24.au");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_codec_rate_channels_and_depth() {
        let result = probed(S16);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Au, Some(100))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::PcmS16be));
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.codec_tag),
            (Some(8000), Some(1), 3)
        );
        assert_eq!(stream.bits_per_raw_sample, None);
        assert_eq!(
            probed(S24).streams.first().and_then(|s| s.bits_per_raw_sample),
            Some(24)
        );
    }

    #[test]
    fn the_annotation_gives_format_tags_in_the_order_ffprobe_prints_them() {
        let keys: Vec<String> = probed(TAGGED).format.tags.into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["title", "artist", "album", "track", "genre"]);
    }

    #[test]
    fn a_non_pcm_or_mismatched_file_is_left_to_ffprobe() {
        let mut adpcm = S16.to_vec();
        adpcm
            .get_mut(12..16)
            .expect("encoding")
            .copy_from_slice(&23u32.to_be_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&adpcm)),
            Err(Error::Unsupported(text)) if text.contains("ADPCM") || text.contains("not PCM") || text.contains("AU")
        ));
        assert!(probe(&mut SliceSource::new(&S16[..20])).is_err());
        assert!(probe(&mut SliceSource::new(b".snd")).is_err());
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
            let mut data = S16[..24].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
