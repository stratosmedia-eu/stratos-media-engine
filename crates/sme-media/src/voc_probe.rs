// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the Creative Voice probe, 2026-11-02.
// Derived from: ffmpeg/libavformat/voc_dec.c @ 1041abdc962f

//! The Creative Voice probe: what `voc_probe` and `voc_read_header` make of a `.voc` file with PCM.
//!
//! **Served:** a VOC file ([`voc_header::parse`]) whose first audio block is a voice data block (type 1), an extended block
//! (type 8, followed by a voice data block) or a new voice data block (type 9), then only continuation blocks (type 2), then
//! the terminator exactly at the end of the file. The codec is one of the PCM codecs of the header (`pcm_u8`, `pcm_s16le`,
//! `pcm_alaw`, `pcm_mulaw`). The duration is the reader's estimate from the bit rate (VOC sets no duration):
//! `round((file size - 26) * 8 * rate / bit_rate)` with `bit_rate = rate * channels * bits`, where 26 is the file header.
//! **Falls back** ([`Error::Unsupported`] with the reason): ADPCM, any other block type, a file without a terminator or with
//! bytes after it, a block that runs past the end, more than [`MAX_BLOCKS`] blocks.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::voc_header;

/// The file header size (`voc_read_header` reads 26 bytes before the first block).
const FILE_HEADER_BYTES: u64 = 26;
/// Largest block count walked (security.md "limits on everything").
const MAX_BLOCKS: u64 = 1 << 20;
const BLOCK_EOF: u8 = 0x00;
const BLOCK_VOICE_DATA: u8 = 0x01;
const BLOCK_VOICE_CONTINUATION: u8 = 0x02;
const BLOCK_EXTENDED: u8 = 0x08;
const BLOCK_NEW_VOICE_DATA: u8 = 0x09;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codec, sample format and bits per sample of a VOC codec name.
fn codec_of(name: &str) -> Option<(CodecId, &'static str, u32)> {
    Some(match name {
        "pcm_u8" => (CodecId::PcmU8, "u8", 8),
        "pcm_s16le" => (CodecId::PcmS16le, "s16", 16),
        "pcm_alaw" => (CodecId::PcmAlaw, "s16", 8),
        "pcm_mulaw" => (CodecId::PcmMulaw, "s16", 8),
        _ => return None,
    })
}

/// Probes a Creative Voice file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < FILE_HEADER_BYTES + 1 {
        return unsupported("a file too short for the VOC probe");
    }
    let mut prefix = vec![0u8; usize::try_from(len.min(FILE_HEADER_BYTES + 16)).unwrap_or(42)];
    source.read_exact_at(0, &mut prefix)?;
    let score = voc_header::probe_score(&prefix);
    if score != voc_header::PROBE_MAX {
        return unsupported("not a VOC file FFmpeg detects with full confidence");
    }
    let header =
        voc_header::parse(&prefix).map_err(|_| Error::Unsupported("a VOC header this reader does not model"))?;
    let Some((codec, sample_fmt, codec_bits)) = codec_of(header.codec_name) else {
        return unsupported("a VOC codec other than PCM");
    };
    if header.channels == 0 || header.channels > 2 || header.sample_rate == 0 {
        return unsupported("a VOC channel count or rate outside the served shapes");
    }

    // Walk the blocks: the first audio block, then continuations, then the terminator at the end of the file.
    let mut position = FILE_HEADER_BYTES;
    let mut blocks: u64 = 0;
    let mut expect_voice_after_extended = false;
    let mut voice_seen = false;
    loop {
        if blocks >= MAX_BLOCKS {
            return unsupported("more VOC blocks than the probe walks");
        }
        if position >= len {
            return unsupported("a VOC file without its terminator");
        }
        let mut kind = [0u8; 1];
        source.read_exact_at(position, &mut kind)?;
        let kind = kind[0];
        if kind == BLOCK_EOF {
            if position + 1 != len {
                return unsupported("bytes after the VOC terminator");
            }
            break;
        }
        if len - position < 4 {
            return unsupported("a VOC block header cut by the end of the file");
        }
        let mut size_bytes = [0u8; 3];
        source.read_exact_at(position + 1, &mut size_bytes)?;
        let size = u64::from(size_bytes[0]) | u64::from(size_bytes[1]) << 8 | u64::from(size_bytes[2]) << 16;
        let end = position + 4 + size;
        if end > len {
            return unsupported("a VOC block that runs past the end of the file");
        }
        match kind {
            BLOCK_EXTENDED if !voice_seen && blocks == 0 => expect_voice_after_extended = true,
            BLOCK_VOICE_DATA | BLOCK_NEW_VOICE_DATA if !voice_seen && (blocks == 0 || expect_voice_after_extended) => {
                voice_seen = true;
                expect_voice_after_extended = false;
            }
            BLOCK_VOICE_CONTINUATION if voice_seen => {}
            _ => return unsupported("a VOC block type the probe does not serve"),
        }
        blocks += 1;
        position = end;
    }
    if !voice_seen {
        return unsupported("a VOC file without an audio block");
    }

    // `estimate_timings_from_bit_rate`: the stream has no duration, so the bit rate estimates it (av_rescale rounds to nearest).
    let rate = u64::from(header.sample_rate);
    let channels = u64::from(header.channels);
    let bit_rate = rate * channels * u64::from(codec_bits);
    let numerator = u128::from(len - FILE_HEADER_BYTES) * 8 * u128::from(rate);
    let frames = u64::try_from((numerator + u128::from(bit_rate) / 2) / u128::from(bit_rate)).unwrap_or(0);
    if frames == 0 {
        return unsupported("no samples");
    }
    let Some(duration_us) = TimeValue::new(frames, header.sample_rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational { num: 1, den: rate };
    // ffprobe prints no channel layout for VOC (mono and stereo measured on the variants).
    let channel_layout = None;
    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or_default();
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(header.sample_rate),
        channels: Some(header.channels),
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
            container: Container::Voc,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(score)),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: FILE_HEADER_BYTES + 32,
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const U8: &[u8] = include_bytes!("../tests/fixtures/voc/h277b_u8_8k.voc");
    const S16_STEREO: &[u8] = include_bytes!("../tests/fixtures/voc/h277b_s16_st.voc");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_blocks_give_codec_rate_channels_and_the_estimated_duration() {
        let result = probed(U8);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Voc, Some(100))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::PcmU8));
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.bit_rate),
            (Some(8000), Some(1), Some(64000))
        );
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(1611));
        assert!(
            probed(S16_STEREO)
                .streams
                .first()
                .is_some_and(|s| matches!(s.codec, CodecId::PcmS16le))
        );
    }

    #[test]
    fn a_missing_terminator_or_trailing_bytes_are_left_to_ffprobe() {
        assert!(matches!(
            probe(&mut SliceSource::new(&U8[..U8.len() - 1])),
            Err(Error::Unsupported(text)) if text.contains("terminator")
        ));
        let mut junk = U8.to_vec();
        junk.push(7);
        assert!(matches!(
            probe(&mut SliceSource::new(&junk)),
            Err(Error::Unsupported(text)) if text.contains("after the VOC terminator")
        ));
        assert!(probe(&mut SliceSource::new(b"Creative Voice File")).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..U8.len().min(300) {
            let _ = probe(&mut SliceSource::new(U8.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_blocks_after_the_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = U8[..26].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
