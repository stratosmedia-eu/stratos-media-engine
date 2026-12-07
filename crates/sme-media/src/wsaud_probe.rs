// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 The FFmpeg Project
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the Westwood Studios AUD probe, 2026-11-02.
// Derived from: ffmpeg/libavformat/westwood_aud.c @ 1041abdc962f

//! The Westwood Studios AUD probe: what `wsaud_probe` and `wsaud_read_header` make of an `.aud` file of IMA ADPCM.
//!
//! **Served:** a header ([`wsaud_header::parse`]) of codec `adpcm_ima_ws` with one or two channels whose chunks, each a
//! 8-byte head (compressed size, uncompressed size, signature `0x0000DEAF`) and its body, run exactly to the end of the file.
//! The duration is the reader's count, measured on the reference: the sum of the uncompressed sizes over two, plus 16 samples
//! per chunk, over the channel count (integer division). **Falls back** ([`Error::Unsupported`] with the reason): SND1, a cut
//! or extended file, a chunk that breaks the signature, more chunks than [`MAX_CHUNKS`], and a header the reader refuses.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::wsaud_header;

/// Largest chunk count walked. Each chunk is an 8-byte read; a file with more chunks goes to ffprobe (security.md "limits on
/// everything").
const MAX_CHUNKS: u64 = 1 << 20;
/// Samples the reference counts for every chunk on top of its uncompressed size (measured on the reference).
const SAMPLES_PER_CHUNK: u64 = 16;
/// The chunk signature (`0x0000DEAF`, little-endian).
const CHUNK_SIGNATURE: [u8; 4] = [0xaf, 0xde, 0x00, 0x00];

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes a Westwood AUD file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < 20 {
        return unsupported("a file too short for the AUD probe");
    }
    let mut prefix = [0u8; 20];
    source.read_exact_at(0, &mut prefix)?;
    if wsaud_header::probe_score(&prefix) != wsaud_header::PROBE_SCORE {
        return unsupported("not an AUD file FFmpeg detects");
    }
    let header =
        wsaud_header::parse(&prefix).map_err(|_| Error::Unsupported("an AUD header this reader does not model"))?;
    if header.codec_name != "adpcm_ima_ws" {
        return unsupported("an AUD codec other than IMA ADPCM");
    }
    let (channels, channel_layout) = match header.channels {
        1 => (1u64, Some("mono")),
        2 => (2u64, Some("stereo")),
        _ => return unsupported("an AUD channel count other than 1 or 2"),
    };

    // Walk the chunks: each must sit inside the file and end exactly at its end.
    let mut position = u64::try_from(wsaud_header::HEADER_SIZE).unwrap_or(12);
    let mut uncompressed_total: u64 = 0;
    let mut chunks: u64 = 0;
    while position < len {
        if chunks >= MAX_CHUNKS {
            return unsupported("more AUD chunks than the probe walks");
        }
        if len - position < 8 {
            return unsupported("trailing bytes after the last AUD chunk");
        }
        let mut head = [0u8; 8];
        source.read_exact_at(position, &mut head)?;
        if head[4..8] != CHUNK_SIGNATURE {
            return unsupported("an AUD chunk without the signature");
        }
        let compressed = u64::from(u16::from_le_bytes([head[0], head[1]]));
        let uncompressed = u64::from(u16::from_le_bytes([head[2], head[3]]));
        let end = position + 8 + compressed;
        if end > len {
            return unsupported("an AUD chunk that runs past the end of the file");
        }
        uncompressed_total = uncompressed_total.saturating_add(uncompressed);
        chunks += 1;
        position = end;
    }
    if chunks == 0 {
        return unsupported("no AUD chunks");
    }

    let total = (uncompressed_total / 2 + SAMPLES_PER_CHUNK * chunks) / channels;
    let frames = total;
    if frames == 0 {
        return unsupported("no samples");
    }
    let rate = header.sample_rate;
    if rate == 0 {
        return unsupported("a sample rate of 0");
    }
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
    let codec = CodecId::AdpcmImaWs;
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
        channels: Some(u32::try_from(channels).unwrap_or(1)),
        channel_layout,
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
            container: Container::Wsaud,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(wsaud_header::PROBE_SCORE)),
            start_time: None,
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: 20 + 32,
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const MONO: &[u8] = include_bytes!("../tests/fixtures/wsaud/h283_mono_22k.aud");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/wsaud/h283_st_22k.aud");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_and_the_chunks_give_rate_layout_and_duration() {
        let result = probed(MONO);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Wsaud, Some(50))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::AdpcmImaWs));
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.channel_layout),
            (Some(22050), Some(1), Some("mono"))
        );
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(6680));
        assert_eq!(
            probed(STEREO).streams.first().and_then(|s| s.channel_layout),
            Some("stereo")
        );
    }

    #[test]
    fn a_cut_or_extended_file_is_left_to_ffprobe() {
        let mut extended = MONO.to_vec();
        extended.push(0);
        assert!(matches!(
            probe(&mut SliceSource::new(&extended)),
            Err(Error::Unsupported(text)) if text.contains("trailing bytes")
        ));
        assert!(probe(&mut SliceSource::new(&MONO[..40])).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MONO.len().min(300) {
            let _ = probe(&mut SliceSource::new(MONO.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_chunks_after_the_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO[..12].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
